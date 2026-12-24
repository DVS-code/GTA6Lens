use alloc::{format, vec, vec::Vec};
use zrox::appearance::Item;
use zrox::menu::{Event, Menu, Page, Row};
use zrox::{Game, Result};

use crate::{catalog_data as data, looks, say, wardrobe};

pub const STUDIO: u32 = 136;
pub const AREA: u32 = 137;
/// One tattoo's page: apply it or take it off (it stays tried on while the page is open).
pub const ITEM: u32 = 472;

pub fn display_name(hash: u32, fallback: &'static str) -> &'static str {
    let label = crate::garment_names::catalog_label(hash);
    label.name.or(label.style).unwrap_or(fallback)
}

pub fn page() -> Page {
    let mut rows = vec![Row::action("Remove All Tattoos")];
    rows.extend(data::ZONES.iter().enumerate().map(|(zone, name)| {
        Row::submenu(*name).detail(format!("{}", data::TATTOOS.iter().filter(|item| item.2 as usize == zone).count()))
    }));
    Page::new(STUDIO, "Tattoo Studio", rows)
}

fn worn(g: &Game<'_>, area: Option<usize>) -> Result<Vec<Item>> {
    let ped = g.player()?;
    let model = ped.model()?;
    Ok(ped.worn_items(g)?.into_iter().filter(|&item| {
        if let Some(known) = data::TATTOOS.iter().find(|entry| entry.0 == item.hash) {
            return area.is_none_or(|area| known.2 as usize == area);
        }
        let (slot, mesh) = wardrobe::part(g, model, item);
        if let Some(area) = area {
            data::TATTOOS.iter().any(|entry| entry.1 == slot && entry.2 as usize == area)
        } else {
            wardrobe::is_tattoo(slot, mesh)
        }
    }).collect())
}

fn remove(g: &Game<'_>, area: Option<usize>, state: &looks::EditState) -> Result<()> {
    let items = worn(g, area)?;
    if items.is_empty() {
        say(g, "No tattoos equipped in this area");
        return Ok(());
    }
    looks::remove(g, items, state.clone())
}

#[derive(Default)]
pub struct Studio {
    area: usize,
    listed: Vec<usize>,
    /// The tattoo whose page is open (an index into the catalog's tattoos).
    chosen: Option<usize>,
    /// What was worn before the try-on, so rows tell kept tattoos from tried-on ones.
    committed: Option<Vec<Item>>,
}

impl Studio {
    /// Marks the look kept before a try-on.
    pub fn set_committed(&mut self, committed: Option<Vec<Item>>) {
        self.committed = committed;
    }

    /// The tattoo whose page is open, as an item.
    pub fn chosen(&self) -> Option<Item> {
        self.chosen.map(|i| Item { hash: data::TATTOOS[i].0, variant: 0 })
    }

    pub fn chosen_name(&self) -> alloc::string::String {
        self.chosen.map_or_else(alloc::string::String::new, |i| display_name(data::TATTOOS[i].0, data::TATTOOS[i].4).into())
    }

    /// Opens the page of an area list row's tattoo.
    pub fn open_item(&mut self, g: &Game<'_>, menu: &mut Menu, row: usize) {
        let Some(&i) = row.checked_sub(1).and_then(|n| self.listed.get(n)) else { return };
        self.chosen = Some(i);
        let page = self.item_page(g);
        menu.push(page);
    }

    fn item_page(&self, g: &Game<'_>) -> Page {
        let Some(i) = self.chosen else { return Page::new(ITEM, "Tattoo", Vec::new()) };
        let hash = data::TATTOOS[i].0;
        let worn = worn(g, None).unwrap_or_default();
        let kept = self.committed.as_deref().unwrap_or(&worn);
        let applied = kept.iter().any(|w| w.hash == hash);
        let trying = !applied && worn.iter().any(|w| w.hash == hash);
        let label = crate::garment_names::catalog_label(hash);
        let finish = label.name.and(label.style);
        let state = if applied { "Applied" } else if trying { "Trying On" } else { "Not Applied" };
        let with_finish = |state: &str| finish.map_or_else(|| alloc::string::String::from(state), |f| format!("{f} · {state}"));
        let rows = vec![
            Row::action("Apply Tattoo").detail(with_finish(state))
                .description("Keeps this tattoo. Back without it puts back what you had."),
            Row::action("Remove Tattoo").detail(if applied { "Applied" } else { "Not Applied" })
                .description("Takes this tattoo off."),
        ];
        Page::new(ITEM, display_name(hash, data::TATTOOS[i].4), rows).with_verbatim_text()
    }

    fn rows(&mut self, g: &Game<'_>, query: &str) -> Vec<Row> {
        let query = query.trim().to_ascii_lowercase();
        let worn_now = worn(g, Some(self.area)).unwrap_or_default();
        let worn: Vec<Item> = match &self.committed {
            Some(kept) => kept.iter().copied().filter(|k| data::TATTOOS.iter().any(|t| t.0 == k.hash && t.2 as usize == self.area)).collect(),
            None => worn_now.clone(),
        };
        self.listed = data::TATTOOS.iter().enumerate()
            .filter(|(_, entry)| entry.2 as usize == self.area &&
                display_name(entry.0, entry.4).to_ascii_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect();
        self.listed.sort_by(|&a, &b| {
            let name = |i: usize| display_name(data::TATTOOS[i].0, data::TATTOOS[i].4);
            crate::garage::natural_cmp(name(a), name(b)).then(data::TATTOOS[a].0.cmp(&data::TATTOOS[b].0))
        });
        let zone = data::ZONES[self.area];
        let mut rows = vec![Row::action(format!("Remove Tattoos From {zone}"))
            .description("Takes off every tattoo here. Highlight to preview, A to keep.")];
        rows.extend(self.listed.iter().map(|&i| {
            let item = &data::TATTOOS[i];
            let equipped = worn.iter().any(|w| w.hash == item.0);
            let trying = !equipped && worn_now.iter().any(|w| w.hash == item.0);
            let label = crate::garment_names::catalog_label(item.0);
            let finish = label.name.and(label.style);
            let state = if equipped { "Applied" } else if trying { "Trying On" } else { "Not Applied" };
            Row::submenu(display_name(item.0, item.4))
                .detail(finish.map_or_else(|| alloc::string::String::from(state), |finish| format!("{finish} · {state}")))
                .description("Highlight to try it on. A: Apply or Remove.")
        }));
        rows
    }

    pub fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: &Event, state: &looks::EditState) -> Result<bool> {
        match *event {
            Event::Selected { page: STUDIO, row: 0 } => remove(g, None, state)?,
            Event::Selected { page: STUDIO, row } => {
                if let Some(&zone) = data::ZONES.get(row - 1) {
                    self.area = row - 1;
                    let rows = self.rows(g, "");
                    menu.push(Page::new(AREA, zone, rows).with_search().with_verbatim_text());
                }
            }
            Event::Search { page: AREA, ref text } => {
                let rows = self.rows(g, text);
                if let Some(page) = menu.page_mut() {
                    page.set_rows(rows);
                }
            }
            // Kept by the trainer's try-on, which knows what was worn before the preview.
            Event::Selected { page: AREA, .. } => return Ok(false),
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// What trying on (or, with `choosing`, keeping) an area row does, against what was worn
    /// before the preview: a tattoo you don't have is put on, one you have is taken off when
    /// chosen, and the first row takes off the area's tattoos.
    pub fn try_on_action(&self, g: &Game<'_>, row: usize, committed: &[Item], choosing: bool) -> crate::dressing::Action {
        use crate::dressing::Action;
        if row == 0 {
            let area = worn(g, Some(self.area)).unwrap_or_default();
            let kept: Vec<Item> = committed.iter().copied().filter(|i| !area.iter().any(|a| a.hash == i.hash)).collect();
            return if kept.len() == committed.len() { Action::Nothing } else { Action::Set(kept) };
        }
        let Some(&i) = self.listed.get(row - 1) else { return Action::Nothing };
        let hash = data::TATTOOS[i].0;
        if committed.iter().any(|w| w.hash == hash) {
            if !choosing {
                return Action::Nothing;
            }
            return Action::Set(committed.iter().copied().filter(|w| w.hash != hash).collect());
        }
        let mut look = committed.to_vec();
        look.push(Item { hash, variant: 0 });
        Action::Set(look)
    }

    pub fn try_on_label(&self, row: usize, committed: &[Item]) -> alloc::string::String {
        if row == 0 {
            return format!("Removed tattoos from {}", data::ZONES[self.area]);
        }
        let Some(&i) = self.listed.get(row - 1) else { return "Tattoo".into() };
        let (hash, _, _, _, fallback) = data::TATTOOS[i];
        let name = display_name(hash, fallback);
        if committed.iter().any(|w| w.hash == hash) { format!("Removed {name}") } else { format!("Added {name}") }
    }

    /// Whether the showcase camera should frame the body for this page.
    pub fn showcase(&self, page: u32) -> bool {
        page == STUDIO || page == AREA || page == ITEM
    }

    pub fn refresh(&mut self, g: &Game<'_>, menu: &mut Menu) {
        if let Some(page) = menu.open_page_mut(AREA) {
            let query = page.search.clone().unwrap_or_default();
            page.set_rows(self.rows(g, &query));
        }
        if let Some(page) = menu.open_page_mut(ITEM) {
            page.set_rows(self.item_page(g).rows);
        }
    }
}
