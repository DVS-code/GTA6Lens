use alloc::{format, string::{String, ToString}, vec, vec::Vec};
use zrox::{Error, Game, Model, Result, Weapon, WeaponModel};
use zrox::menu::{Event, Menu, Page, Row};

use crate::{looks, say};

pub const OUTFITS: u32 = 41;
const LOADOUTS: u32 = 42;
const PRESET: u32 = 43;
const ATTACHMENTS: u32 = 44;
const WEAPON_ATTACHMENTS: u32 = 45;
const BUILDER: u32 = 350;
const PICK_WEAPON: u32 = 351;

/// Whether `page` is Build A Loadout or its weapon choices (they show the weapon's picture).
pub fn shows_weapons(page: u32) -> bool {
    matches!(page, BUILDER | PICK_WEAPON)
}
const BUILD_SLOTS: [&str; 6] = ["Long Gun 1", "Long Gun 2", "Handgun 1", "Handgun 2", "Melee", "Throwable"];

#[derive(Clone, Copy)]
enum Kind {
    Outfit,
    Loadout,
}

impl Kind {
    fn key(self) -> &'static str {
        match self {
            Self::Outfit => "saved-outfit",
            Self::Loadout => "saved-loadout",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Outfit => "Outfit",
            Self::Loadout => "Loadout",
        }
    }

    fn id(self) -> u32 {
        match self {
            Self::Outfit => OUTFITS,
            Self::Loadout => LOADOUTS,
        }
    }

    fn records(self, g: &Game<'_>) -> Vec<u64> {
        g.store().get(self.key()).unwrap_or_default().split(',').filter_map(|s| s.parse().ok()).collect()
    }

    fn set_records(self, g: &Game<'_>, records: &[u64]) -> Result<()> {
        let list = records.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
        g.store().set(self.key(), list)
    }

    fn data_key(self, id: u64) -> String {
        format!("{}.{id}", self.key())
    }

    fn name_key(self, id: u64) -> String {
        format!("{}.name", self.data_key(id))
    }

    fn name(self, g: &Game<'_>, id: u64) -> String {
        g.store().get(&self.name_key(id)).unwrap_or_else(|| format!("{} {id}", self.label()))
    }

    fn page(self, g: &Game<'_>) -> Page {
        let mut rows = vec![Row::action(format!("Save Current {}", self.label()))];
        if matches!(self, Self::Loadout) {
            rows.push(Row::submenu("Build A Loadout"));
        }
        rows.extend(self.records(g).into_iter().map(|id| Row::submenu(self.name(g, id))));
        let title = match self {
            Self::Outfit => "Saved Outfits",
            Self::Loadout => "Saved Weapon Loadouts",
        };
        Page::new(self.id(), title, rows)
    }

    fn save(self, g: &Game<'_>, data: String) -> Result<()> {
        let mut records = self.records(g);
        let id = records.iter().copied().max().unwrap_or(0).checked_add(1)
            .ok_or(Error::Refused("the save index is full"))?;
        g.store().set(&self.data_key(id), data)?;
        g.store().remove(&self.name_key(id));
        records.push(id);
        self.set_records(g, &records)?;
        say(g, &format!("Saved {}", self.name(g, id)));
        Ok(())
    }
}

pub fn outfits_page(g: &Game<'_>) -> Page {
    Kind::Outfit.page(g)
}

pub fn loadouts_page(g: &Game<'_>) -> Page {
    Kind::Loadout.page(g)
}

pub fn rename(g: &Game<'_>, menu: &mut Menu, key: String, initial: String) -> Result<()> {
    let shown = initial.clone();
    g.ask_text("Rename", &shown, move |g, value| {
        if let Some(value) = value {
            let name = value.split_whitespace().collect::<Vec<_>>().join(" ");
            if !name.is_empty() {
                let name: String = name.chars().take(48).collect();
                g.store().set(&key, &name)?;
                // The record's page and its row in the list show the new name straight away.
                g.relabel_menu(&initial, &name);
                say(g, &format!("Renamed to {name}"));
            }
        }
        Ok(())
    })?;
    menu.close();
    Ok(())
}

fn save_outfit(g: &Game<'_>, state: &looks::EditState) -> Result<String> {
    if state.get().pending {
        return Err(Error::Refused("wait for the appearance change to finish"));
    }
    let ped = g.player()?;
    let worn = ped.worn_items(g)?;
    if worn.is_empty() {
        return Err(Error::Refused("the current appearance is still loading"));
    }
    let model = ped.model()?;
    Ok(format!("{:016x}|{}", model.hash(), crate::item_list(&worn)))
}

fn load_outfit(g: &Game<'_>, value: &str, _name: String, state: looks::EditState) -> Result<()> {
    let (model, list) = value.split_once('|').ok_or(Error::Refused("saved outfit is incomplete"))?;
    let model = Model::from_hash(u64::from_str_radix(model, 16).map_err(|_| Error::Refused("saved outfit has an invalid model"))?);
    let items = crate::parse_item_list(list);
    if items.is_empty() {
        return Err(Error::Refused("saved outfit contains no items"));
    }
    if g.player()?.model()? == model {
        looks::restore(g, items, state)
    } else {
        Err(Error::Refused("select the outfit's character in Model Changer first"))
    }
}

fn owned_weapons(g: &Game<'_>) -> Result<Vec<WeaponModel>> {
    let ped = g.player()?;
    let mut owned = Vec::new();
    for entry in g.weapons() {
        if entry.group != "Unarmed" && ped.has_weapon(entry.weapon)? {
            owned.push(entry);
        }
    }
    Ok(owned)
}

const FIREARM_GROUPS: &[&str] = &["Pistols", "SMGs", "Assault rifles", "Shotguns", "Sniper rifles", "Machine guns", "Launchers", "Heavy weapons", "Stun guns"];

fn save_loadout(g: &Game<'_>) -> Result<String> {
    let ped = g.player()?;
    let active = ped.weapon_in_hand()?.map_or(0, Weapon::hash);
    let mut inventory = Vec::new();
    for entry in owned_weapons(g)? {
        inventory.push(format!("{:08x}:{}", entry.weapon.hash(), ped.ammo(entry.weapon).unwrap_or(0)));
    }
    if inventory.is_empty() {
        return Err(Error::Refused("you have no weapons to save"));
    }
    Ok(format!("{active:08x}|{}", inventory.join(",")))
}

fn load_loadout(g: &Game<'_>, value: &str) -> Result<()> {
    let malformed = Error::Refused("saved loadout is incomplete");
    let (active, inventory) = value.split_once('|').ok_or(malformed)?;
    let active = Weapon::from_hash(u32::from_str_radix(active, 16).map_err(|_| malformed)?);
    let weapons: Vec<_> = inventory.split(',').map(|part| {
        let (hash, ammo) = part.split_once(':').ok_or(malformed)?;
        Ok((Weapon::from_hash(u32::from_str_radix(hash, 16).map_err(|_| malformed)?), ammo.parse::<u32>().map_err(|_| malformed)?))
    }).collect::<Result<_>>()?;
    let ped = g.player()?;
    let player = ped.handle()?;
    for &(weapon, _) in &weapons {
        if !ped.has_weapon(weapon)? && !ped.can_take_weapon(weapon)? {
            return Err(Error::Refused("this character cannot carry a weapon in the saved loadout"));
        }
    }
    for &(weapon, ammo) in &weapons {
        if !ped.has_weapon(weapon)? {
            ped.give_weapon(weapon, ammo)?;
        }
    }
    let checking = weapons.clone();
    g.when(6000, move |g| {
        g.player().is_ok_and(|p| p.handle().ok() == Some(player)
            && checking.iter().all(|&(weapon, _)| p.has_weapon(weapon).unwrap_or(false)))
    }, move |g, ready| {
        if !ready {
            say(g, "The game did not add every weapon in this loadout");
            return Ok(());
        }
        let ped = g.player()?;
        if ped.handle()? != player {
            return Ok(());
        }
        for (weapon, ammo) in weapons {
            if ammo != 0 || ped.ammo_type(weapon)?.is_some() {
                ped.set_ammo(weapon, ammo)?;
            }
        }
        if active.hash() == 0 {
            ped.holster_weapon()?;
        } else if ped.has_weapon(active)? {
            ped.select_weapon(active)?;
        }
        say(g, "Weapon loadout applied");
        Ok(())
    });
    Ok(())
}

#[derive(Default)]
pub struct Browser {
    selection: Option<(Kind, u64)>,
    attachment_weapons: Vec<WeaponModel>,
    draft: [Option<WeaponModel>; BUILD_SLOTS.len()],
    draft_slot: usize,
    pick_catalog: Vec<WeaponModel>,
    pick_results: Vec<WeaponModel>,
}

impl Browser {
    fn builder_page(&self) -> Page {
        let mut rows: Vec<_> = BUILD_SLOTS.iter().zip(&self.draft).map(|(&slot, value)| {
            Row::submenu(slot).detail(value.as_ref().map_or_else(|| String::from("Empty"), WeaponModel::label))
        }).collect();
        rows.push(Row::action("Save As New Loadout"));
        rows.push(Row::action("Apply Draft"));
        rows.push(Row::action("Clear Draft"));
        Page::new(BUILDER, "Build A Loadout", rows)
    }

    /// The weapon a Build A Loadout row shows: the choice highlighted, or what a slot holds.
    pub fn highlighted_weapon(&self, page: u32, row: usize) -> Option<&WeaponModel> {
        match page {
            PICK_WEAPON => row.checked_sub(1).and_then(|i| self.pick_results.get(i)),
            BUILDER => self.draft.get(row)?.as_ref(),
            _ => None,
        }
    }

    fn builder_weapons(&mut self, query: &str) -> Vec<Row> {
        self.pick_results = zrox::catalog::search_weapons(&self.pick_catalog, query).into_iter().cloned().collect();
        let current = self.draft.get(self.draft_slot).cloned().flatten().map(|w| w.weapon);
        let mark = |on: bool| if on { "now" } else { "" };
        let mut rows = vec![Row::action("Leave Slot Empty").detail(mark(current.is_none()))];
        rows.extend(self.pick_results.iter().map(|weapon| Row::action(weapon.label()).detail(mark(current == Some(weapon.weapon)))));
        rows
    }

    fn draft_value(&self) -> Result<String> {
        let mut weapons = self.draft.iter().flatten();
        let first = weapons.next().ok_or(Error::Refused("choose at least one weapon"))?.weapon.hash();
        let contents = self.draft.iter().enumerate().filter_map(|(slot, weapon)| {
            weapon.as_ref().map(|weapon| {
                let ammo = match slot { 4 => 0, 5 => 1, _ => crate::MENU_AMMO };
                format!("{:08x}:{ammo}", weapon.weapon.hash())
            })
        }).collect::<Vec<_>>().join(",");
        Ok(format!("{first:08x}|{contents}"))
    }

    pub fn attachments(&mut self, g: &Game<'_>) -> Page {
        self.attachment_weapons = match g.player() {
            Ok(me) => owned_weapons(g).unwrap_or_default().into_iter().filter(|w| {
                FIREARM_GROUPS.contains(&crate::weapon_category(w).as_str()) &&
                    me.is_weapon_equipped(w.weapon).unwrap_or(false)
            }).collect(),
            Err(_) => Vec::new(),
        };
        let mut rows: Vec<_> = self.attachment_weapons.iter().map(|w| Row::submenu(w.label()).detail("Equipped")).collect();
        if rows.is_empty() {
            rows.push(Row::action("No Firearms Equipped"));
        }
        Page::new(ATTACHMENTS, "Attachments", rows).with_verbatim_text()
    }

    pub fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: &Event, state: &looks::EditState) -> Result<bool> {
        if let Event::Search { page: PICK_WEAPON, text } = event {
            if let Some(page) = menu.page_mut() {
                page.set_rows(self.builder_weapons(text));
            }
            return Ok(true);
        }
        let Event::Selected { page, row } = *event else { return Ok(false) };
        match page {
            OUTFITS | LOADOUTS => {
                let kind = if page == OUTFITS { Kind::Outfit } else { Kind::Loadout };
                if row == 0 {
                    let data = match kind {
                        Kind::Outfit => save_outfit(g, state)?,
                        Kind::Loadout => save_loadout(g)?,
                    };
                    kind.save(g, data)?;
                    if let Some(page) = menu.page_mut() {
                        page.set_rows(kind.page(g).rows);
                    }
                } else if page == LOADOUTS && row == 1 {
                    menu.push(self.builder_page());
                } else {
                    let offset = if page == LOADOUTS { 2 } else { 1 };
                    if let Some(&id) = kind.records(g).get(row - offset) {
                        self.selection = Some((kind, id));
                        menu.push(Page::new(PRESET, kind.name(g, id), vec![
                            Row::action("Apply"),
                            Row::action("Rename"),
                            Row::action("Overwrite").description(match kind {
                                Kind::Outfit => "Saves what you're wearing now over this outfit.",
                                Kind::Loadout => "Saves the weapons you carry now over this loadout.",
                            }),
                            Row::action("Delete"),
                        ]).with_verbatim_text());
                    }
                }
            }
            BUILDER if row < BUILD_SLOTS.len() => {
                self.draft_slot = row;
                self.pick_catalog = g.weapons().into_iter().filter(|weapon| {
                    let category = crate::weapon_category(weapon);
                    match row {
                        0 | 1 => FIREARM_GROUPS.contains(&category.as_str())
                            && !matches!(category.as_str(), "Pistols" | "Stun guns"),
                        2 | 3 => matches!(category.as_str(), "Pistols" | "Stun guns"),
                        4 => category == "Melee",
                        _ => category == "Throwables",
                    }
                }).collect();
                menu.push(Page::new(PICK_WEAPON, BUILD_SLOTS[row], self.builder_weapons("")).with_search());
            }
            BUILDER => {
                match row - BUILD_SLOTS.len() {
                    0 => {
                        Kind::Loadout.save(g, self.draft_value()?)?;
                        if let Some(page) = menu.open_page_mut(LOADOUTS) {
                            page.set_rows(loadouts_page(g).rows);
                        }
                    }
                    1 => load_loadout(g, &self.draft_value()?)?,
                    2 => {
                        self.draft.fill(None);
                        if let Some(page) = menu.page_mut() {
                            page.set_rows(self.builder_page().rows);
                        }
                    }
                    _ => {}
                }
            }
            PICK_WEAPON => {
                let selected = if row == 0 { None } else {
                    let Some(weapon) = self.pick_results.get(row - 1).cloned() else { return Ok(true) };
                    for slot in &mut self.draft {
                        if slot.as_ref().is_some_and(|other| other.weapon == weapon.weapon) {
                            *slot = None;
                        }
                    }
                    Some(weapon)
                };
                self.draft[self.draft_slot] = selected;
                // Stay on the choices (the new one marked now); the builder under them shows it too.
                let query = menu.page().and_then(|p| p.search.clone()).unwrap_or_default();
                let rows = self.builder_weapons(&query);
                if let Some(page) = menu.page_mut() {
                    page.set_rows(rows);
                }
                let builder = self.builder_page().rows;
                if let Some(page) = menu.open_page_mut(BUILDER) {
                    page.set_rows(builder);
                }
            }
            PRESET => {
                let Some((kind, id)) = self.selection else { return Ok(true) };
                match row {
                    0 => {
                        let value = g.store().get(&kind.data_key(id)).ok_or(Error::Refused("save is missing"))?;
                        match kind {
                            Kind::Outfit => load_outfit(g, &value, kind.name(g, id), state.clone())?,
                            Kind::Loadout => load_loadout(g, &value)?,
                        }
                    }
                    1 => rename(g, menu, kind.name_key(id), kind.name(g, id))?,
                    2 => {
                        let data = match kind {
                            Kind::Outfit => save_outfit(g, state)?,
                            Kind::Loadout => save_loadout(g)?,
                        };
                        g.store().set(&kind.data_key(id), data)?;
                        say(g, &format!("Overwrote {}", kind.name(g, id)));
                    }
                    3 => {
                        let mut records = kind.records(g);
                        records.retain(|&i| i != id);
                        kind.set_records(g, &records)?;
                        let _ = g.store().remove(&kind.data_key(id));
                        let _ = g.store().remove(&kind.name_key(id));
                        self.selection = None;
                        menu.pop();
                        if let Some(page) = menu.page_mut() {
                            page.set_rows(kind.page(g).rows);
                        }
                    }
                    _ => {}
                }
            }
            ATTACHMENTS => {
                if let Some(weapon) = self.attachment_weapons.get(row) {
                    if g.player()?.is_weapon_equipped(weapon.weapon)? {
                        menu.push(Page::new(WEAPON_ATTACHMENTS, weapon.label(), vec![
                            Row::action("Attachment Editor Unavailable")
                                .description("This game build's Ammu-Nation editor is unavailable from the trainer."),
                        ]).with_verbatim_text());
                    }
                }
            }
            WEAPON_ATTACHMENTS => {}
            _ => return Ok(false),
        }
        Ok(true)
    }
}
