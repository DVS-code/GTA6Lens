//! NPC outfit edits retain the original item variants for restoration.

use alloc::{collections::BTreeMap, rc::Rc, vec, vec::Vec};
use core::cell::RefCell;

use zrox::appearance::{Item, Outfit, with_outfit_tags};
use zrox::{Flow, Game, Page, Ped, Row, ScriptHandle, TaskId};

use crate::{jiggle_pose::Actor, looks, npc_body, openvi_assets, ward_item_key, wardrobe};

pub const PAGE: u32 = 377;
const BATCH: usize = 12;
const MAX_OUTFIT_REQUESTS: usize = 4;
const POLL_MS: u64 = 30;
const DISCOVERY_MS: u64 = 400;
const RETRY_MS: u64 = 1_250;

#[derive(Default)]
struct Settings {
    all: bool,
    female: bool,
}

impl Settings {
    fn removes(&self, female: bool) -> bool {
        self.all || self.female && female
    }

    fn active(&self) -> bool {
        self.all || self.female
    }
}

struct Edited {
    actor: Actor,
    handle: ScriptHandle,
    female: bool,
    original: Vec<Item>,
    body: Vec<Item>,
    repair: bool,
    in_flight: bool,
    retry_at: u64,
    failures: u32,
}

#[derive(Default)]
struct State {
    settings: Settings,
    records: BTreeMap<usize, Edited>,
    visited: BTreeMap<usize, Actor>,
    queue: Vec<(usize, u32)>,
    cursor: usize,
    discover_at: u64,
    requests: usize,
    timer: Option<TaskId>,
    owners: [Option<zrox::__private::rt::engine::PedOutfitRequest>; npc_body::OWNERS.len()],
}

#[derive(Clone, Default)]
pub struct NpcClothes(Rc<RefCell<State>>);

impl NpcClothes {
    pub fn page(&self) -> Page {
        let state = self.0.borrow();
        Page::new(PAGE, "NPCs", vec![
            Row::toggle("Remove All Clothes From All NPCs", state.settings.all)
                .description("Removes clothing from loaded adult NPCs. Turn off to restore their original outfits."),
            Row::toggle("Remove All Clothes From All Female NPCs", state.settings.female)
                .description("Removes clothing from loaded adult female NPCs. Turn off to restore their original outfits unless the all-NPC toggle is on."),
        ])
    }

    pub fn toggle(&self, g: &Game<'_>, row: usize, on: bool, edit: looks::EditState) {
        {
            let mut state = self.0.borrow_mut();
            match row {
                0 => state.settings.all = on,
                1 => state.settings.female = on,
                _ => return,
            }
            state.visited.clear();
            state.queue.clear();
            state.cursor = 0;
            state.discover_at = 0;
            if state.timer.is_none() {
                let this = self.clone();
                let busy = edit.clone();
                state.timer = Some(g.every(POLL_MS, move |g| {
                    if !busy.get().pending {
                        this.tick(g);
                    }
                    let mut state = this.0.borrow_mut();
                    if !state.settings.active() && state.records.is_empty() && state.requests == 0 {
                        state.timer = None;
                        state.visited.clear();
                        state.queue.clear();
                        state.owners = Default::default();
                        return Ok(Flow::Stop);
                    }
                    Ok(Flow::Continue)
                }));
            }
        }
        if !edit.get().pending {
            self.tick(g);
        }
    }

    fn tick(&self, g: &Game<'_>) {
        let Ok(me) = g.player() else { return };
        let player = me.address();
        let parked = g.parked_player().map(|p| p.address());
        let center = me.position().unwrap_or_default();
        let now = g.now_ms();
        let mut state = self.0.borrow_mut();
        if state.settings.active() && state.cursor >= state.queue.len() && now >= state.discover_at {
            state.records.retain(|_, record| record.actor.is_live() || record.in_flight);
            state.visited.retain(|_, actor| actor.is_live());
            let mut nearby: Vec<_> = g.peds().into_iter().filter_map(|ped| {
                let address = ped.address();
                if address == player || Some(address) == parked || state.visited.contains_key(&address)
                    || state.records.contains_key(&address) {
                    return None;
                }
                let position = ped.position().ok()?;
                let delta = position - center;
                Some((delta.dot(delta), address, ped.slot()))
            }).collect();
            nearby.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            state.queue = nearby.into_iter().map(|(_, address, slot)| (address, slot)).collect();
            state.cursor = 0;
            state.discover_at = now + DISCOVERY_MS;
        }
        if state.settings.active() {
            // A failed capture leaves the NPC eligible for the next discovery pass.
            let stop = (state.cursor + BATCH).min(state.queue.len());
            while state.cursor < stop {
                let (address, slot) = state.queue[state.cursor];
                state.cursor += 1;
                if address == player || Some(address) == parked {
                    continue;
                }
                if let Some(ped) = g.ped_at(address, slot) {
                    strip(g, &mut state, &ped);
                }
            }
        }
        let room = MAX_OUTFIT_REQUESTS.saturating_sub(state.requests);
        let mut ready: Vec<_> = state.records.iter().filter_map(|(&address, record)| {
            if address == player || Some(address) == parked || record.in_flight || record.retry_at > now {
                return None;
            }
            let restore = !state.settings.removes(record.female);
            if !restore && !record.repair {
                return None;
            }
            let at = record.actor.position()?;
            let delta = at - center;
            Some((!restore, delta.dot(delta), address))
        }).collect();
        state.records.retain(|_, record| record.actor.is_live() || record.in_flight);
        ready.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
        drop(state);
        for (repair, _, address) in ready.into_iter().take(room) {
            self.apply(g, address, repair);
        }
    }

    fn apply(&self, g: &Game<'_>, address: usize, repair: bool) {
        let (actor, handle, wanted, tag) = {
            let state = self.0.borrow();
            let Some(record) = state.records.get(&address) else { return };
            let wanted = if repair { &record.body } else { &record.original };
            let tag = if record.female { npc_body::FEMALE_TAG } else { npc_body::MALE_TAG };
            (record.actor, record.handle, wanted.clone(), tag)
        };
        let Some(ped) = g.ped_from_handle(handle).filter(|p| p.address() == address) else {
            self.0.borrow_mut().records.remove(&address);
            return;
        };
        let outfit = match Outfit::new(g) {
            Ok(outfit) => outfit,
            Err(error) => {
                self.finished(g, address, actor, repair, Err(error));
                return;
            }
        };
        if !with_outfit_tags(g, &[tag], || wanted.iter().all(|&item| looks::add_item(g, outfit, item))) {
            outfit.release(g);
            self.finished(g, address, actor, repair, Err(zrox::Error::Refused("an outfit item was unavailable")));
            return;
        }
        let keys: Vec<_> = wanted.into_iter().map(ward_item_key).collect();
        {
            let mut state = self.0.borrow_mut();
            state.requests += 1;
            state.records.get_mut(&address).unwrap().in_flight = true;
        }
        let this = self.clone();
        if let Err(error) = outfit.apply_owned_with_tags(g, &ped, vec![tag], move |worn| {
            keys.iter().all(|key| worn.iter().any(|&item| ward_item_key(item) == *key))
        }, move |g, result| {
            this.finished(g, address, actor, repair, result);
            Ok(())
        }) {
            self.finished(g, address, actor, repair, Err(error));
        }
    }

    fn finished(&self, g: &Game<'_>, address: usize, actor: Actor, repair: bool, result: zrox::Result<()>) {
        let mut state = self.0.borrow_mut();
        let Some(record) = state.records.get_mut(&address).filter(|r| r.actor == actor) else { return };
        let release_request = record.in_flight;
        record.in_flight = false;
        if !record.actor.is_live() {
            state.records.remove(&address);
        } else if let Err(error) = result {
            record.failures = record.failures.saturating_add(1);
            record.retry_at = g.now_ms() + RETRY_MS * u64::from(record.failures.min(4));
            // Keep the original until restored or the character leaves, even after a refusal.
            if record.failures == 2 {
                zrox::log!("NPC clothes: outfit edit refused, will retry for {address:#x}: {error}");
            }
            if repair && record.failures >= 6 {
                record.repair = false;
                record.retry_at = g.now_ms();
                record.failures = 0;
            }
        } else if repair {
            record.repair = false;
            record.retry_at = g.now_ms();
            record.failures = 0;
        } else {
            state.records.remove(&address);
            state.visited.remove(&address);
        }
        if release_request {
            state.requests -= 1;
        }
    }
}

fn strip(g: &Game<'_>, state: &mut State, ped: &Ped<'_>) {
    let Some(actor) = Actor::from_entity(ped.entity()) else { return };
    if state.records.contains_key(&actor.address) {
        return;
    }
    let female = actor.is_female_human();
    if !state.settings.removes(female) || ped.is_human().ok() != Some(true) {
        state.visited.insert(actor.address, actor);
        return;
    }
    if ped.ready_to_render().ok() != Some(true) {
        return;
    }
    let (Ok(model), Ok(handle), Ok(worn)) = (ped.model(), ped.handle(), ped.worn_items(g)) else { return };
    let Some(class) = npc_body::adult_class(&worn).filter(|class| (class & 1 != 0) == female) else {
        state.visited.insert(actor.address, actor);
        return;
    };
    let tag = if female { npc_body::FEMALE_TAG } else { npc_body::MALE_TAG };
    let worn = with_outfit_tags(g, &[tag], || ped.worn_items(g)).unwrap_or(worn);
    if npc_body::adult_class(&worn).is_none() {
        state.visited.insert(actor.address, actor);
        return;
    }
    let clothing: Vec<_> = worn.iter().copied().filter(|&item| {
        let (slot, drawable) = wardrobe::part(g, model, item);
        wardrobe::is_clothing(slot, drawable)
    }).collect();
    if clothing.is_empty() {
        state.visited.insert(actor.address, actor);
        return;
    }
    let mut body: Vec<_> = worn.iter().copied().filter(|i| !clothing.iter().any(|c| c.hash == i.hash)).collect();
    let existing = body.len();
    let owners = extend_body(g, ped, model, class, &worn, &mut body);
    for (index, name) in npc_body::OWNERS.iter().enumerate() {
        if owners & (1 << index) != 0 && state.owners[index].is_none() {
            state.owners[index] = zrox::Model::from_asset_name(name).and_then(|model| g.hold_population_outfit(model));
        }
    }
    state.records.insert(actor.address, Edited {
        actor, handle, female, original: worn, repair: body.len() > existing,
        body, in_flight: false, retry_at: g.now_ms(), failures: 0,
    });
    // Nearby NPCs start changing on this tick. The remaining assets are assembled by the queue.
    for item in clothing {
        let _ = ped.take_off(item.hash);
    }
}

/// The undressed look of a confirmed adult character the player plays as: what it wears without
/// its clothing, with the model's own nipples and genitals (from its base outfit, appearance or
/// the wardrobe's matching body layers). `None` for anything but a confirmed adult human. The
/// returned holds keep the body layers' wardrobes loaded; keep them while the look is worn.
pub struct NudeLook {
    pub items: Vec<Item>,
    pub tag: u64,
    pub holds: Vec<zrox::__private::rt::engine::PedOutfitRequest>,
}

pub fn nude_look(g: &Game<'_>, ped: &Ped<'_>) -> Option<NudeLook> {
    let actor = Actor::from_entity(ped.entity())?;
    if ped.is_human().ok() != Some(true) {
        return None;
    }
    let female = actor.is_female_human();
    let model = ped.model().ok()?;
    let worn = ped.worn_items(g).ok()?;
    let class = npc_body::adult_class(&worn).filter(|class| (class & 1 != 0) == female)?;
    let tag = if female { npc_body::FEMALE_TAG } else { npc_body::MALE_TAG };
    let worn = with_outfit_tags(g, &[tag], || ped.worn_items(g)).unwrap_or(worn);
    npc_body::adult_class(&worn)?;
    let mut body: Vec<_> = worn.iter().copied().filter(|&item| {
        let (slot, drawable) = wardrobe::part(g, model, item);
        !wardrobe::is_clothing(slot, drawable)
    }).collect();
    let owners = extend_body(g, ped, model, class, &worn, &mut body);
    let holds = npc_body::OWNERS.iter().enumerate()
        .filter(|(index, _)| owners & (1 << index) != 0)
        .filter_map(|(_, name)| zrox::Model::from_asset_name(name).and_then(|owner| g.hold_population_outfit(owner)))
        .collect();
    Some(NudeLook { items: body, tag, holds })
}

fn anatomy(g: &Game<'_>, model: zrox::Model, item: Item) -> Option<&'static str> {
    let (slot, drawable) = wardrobe::part(g, model, item);
    if ["hair", "cull", "blank", "hidden"].iter().any(|tag| drawable.contains(tag)) {
        return None;
    }
    wardrobe::core_region(slot, drawable).filter(|area| matches!(*area, "Genitals" | "Nipples & areolae"))
}

fn extend_body(g: &Game<'_>, ped: &Ped<'_>, model: zrox::Model, class: u8, worn: &[Item], target: &mut Vec<Item>) -> u16 {
    let mut covered: Vec<_> = target.iter().filter_map(|&item| anatomy(g, model, item)).collect();
    if covered.contains(&"Genitals") && covered.contains(&"Nipples & areolae") {
        return 0;
    }
    let base = ped.base_outfit_items(g).unwrap_or_default();
    let appearance = ped.appearance_items(g).unwrap_or_default();
    let archive = openvi_assets::model(model).and_then(|assets| assets.closest_look(worn));
    let mut candidates = worn.to_vec();
    for item in base.into_iter().chain(appearance) {
        candidates.push(item);
        if let Some(area) = anatomy(g, model, item) {
            if !covered.contains(&area) {
                covered.push(area);
                target.push(item);
            }
        }
    }
    for item in archive.into_iter().flatten() {
        if let Some(area) = anatomy(g, model, item) {
            if !covered.contains(&area) {
                covered.push(area);
                target.push(item);
            }
        }
    }
    let mut owners = 0;
    for layer in npc_body::layers(class, &candidates).into_iter().flatten() {
        let area = ["Nipples & areolae", "Genitals"][layer.region];
        if !covered.contains(&area) && !target.iter().any(|item| item.hash == layer.item.hash) {
            covered.push(area);
            owners |= layer.owners;
            target.push(layer.item);
        }
    }
    owners
}

#[cfg(test)]
mod tests {
    use super::Settings;

    #[test]
    fn both_toggles_keep_their_own_scope() {
        let mut settings = Settings { all: true, female: true };
        assert!(settings.removes(true) && settings.removes(false));
        settings.all = false;
        assert!(settings.removes(true));
        assert!(!settings.removes(false));
        settings.female = false;
        assert!(!settings.removes(true));
    }
}
