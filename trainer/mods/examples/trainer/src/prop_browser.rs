use alloc::{collections::BTreeSet, format, vec, vec::Vec};
use zrox::menu::{Event, Menu, Page, Row};
use zrox::{Error, Flow, Game, Model, Result, ScriptHandle, TaskId};

const HOME: u32 = 320;
const SEARCH: u32 = 321;
const GROUP: u32 = 322;
const HISTORY: u32 = 323;
const CATALOG: &str = include_str!("prop-catalog.tsv");

#[derive(Clone, Copy)]
struct Prop {
    group: &'static str,
    label: &'static str,
    model: Model,
}

static SPAWNED: zrox::host::Mutex<Vec<ScriptHandle>> = zrox::host::Mutex::new(Vec::new());
static LOADING: zrox::host::Mutex<Option<(Model, TaskId)>> = zrox::host::Mutex::new(None);

#[derive(Default)]
pub struct Browser {
    available: Vec<Prop>,
    groups: Vec<&'static str>,
    visible: Vec<Prop>,
    recent: Vec<Prop>,
}

fn catalog() -> impl Iterator<Item = Prop> {
    CATALOG.lines().filter_map(|line| {
        let (group, data) = line.split_once('\t')?;
        let (label, hash) = data.split_once('\t')?;
        Some(Prop {
            group,
            label,
            model: Model::from_hash(u64::from_str_radix(hash, 16).ok()?),
        })
    })
}

fn remove(g: &Game<'_>, handle: ScriptHandle) -> Result<bool> {
    let Ok(entity) = g.entity_from_handle(handle) else {
        return Ok(false);
    };
    if entity.as_object().is_none() {
        return Ok(false);
    }
    entity.delete().map(|()| true)
}

pub fn unload(g: &Game<'_>) {
    if let Some((model, task)) = LOADING.lock().take() {
        g.cancel(task);
        g.release_model(model);
    }
    for handle in core::mem::take(&mut *SPAWNED.lock()) {
        let _ = remove(g, handle);
    }
}

fn spawn(g: &Game<'_>, prop: Prop) -> Result<()> {
    if LOADING.lock().is_some() {
        return Err(Error::Refused("another prop is still loading"));
    }
    let active = SPAWNED.lock().clone();
    let live: Vec<_> = active.into_iter().filter(|h| g.entity_from_handle(*h).is_ok()).collect();
    if live.len() >= 40 {
        return Err(Error::Refused("remove some of your spawned props first"));
    }
    *SPAWNED.lock() = live;
    let player = g.player()?;
    let at = player.ahead(4.0)?;
    let heading = player.heading()? + core::f32::consts::PI;
    let model = prop.model;
    g.request_model(model)?;
    let start = g.now_ms();
    let task = g.every(100, move |g| {
        let loaded = g.request_model(model).unwrap_or(false);
        if !loaded && g.now_ms().saturating_sub(start) < 8000 {
            return Ok(Flow::Continue);
        }
        if loaded {
            match g.spawn_object_on_ground(model, at, heading).and_then(|object| object.handle()) {
                Ok(handle) => {
                    SPAWNED.lock().push(handle);
                    crate::say(g, &format!("Placed {}", prop.label));
                }
                Err(e) => crate::say(g, &format!("{e}")),
            }
        } else {
            crate::say(g, "That prop did not finish loading");
        }
        g.release_model(model);
        LOADING.lock().take();
        Ok(Flow::Stop)
    });
    *LOADING.lock() = Some((model, task));
    Ok(())
}

impl Browser {
    pub fn page(&mut self, g: &Game<'_>) -> Page {
        if self.available.is_empty() {
            let models: BTreeSet<_> = g.object_models().into_iter().map(|m| m.hash()).collect();
            self.available = catalog().filter(|entry| models.contains(&entry.model.hash())).collect();
            self.groups = self
                .available
                .iter()
                .map(|p| p.group)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
        }
        let mut rows = vec![
            Row::submenu("Search Props"),
            Row::submenu("Recent Props"),
            Row::action("Remove Most Recent Prop"),
            Row::action("Remove All Spawned Props"),
        ];
        rows.extend(self.groups.iter().map(|g| Row::submenu(*g)));
        Page::new(HOME, "Prop Browser", rows)
    }

    fn match_search(&mut self, search: &str) {
        let search = search.to_ascii_lowercase();
        self.visible = self
            .available
            .iter()
            .filter(|p| {
                let name = p.label.to_ascii_lowercase();
                let group = p.group.to_ascii_lowercase();
                search.split_whitespace().all(|word| name.contains(word) || group.contains(word))
            })
            .copied()
            .take(150)
            .collect();
    }

    fn rows(&self, page: u32) -> Vec<Row> {
        let list = if page == HISTORY { &self.recent } else { &self.visible };
        if list.is_empty() {
            return vec![Row::action("No Props Found")];
        }
        list.iter().map(|p| Row::action(p.label).detail(p.group)).collect()
    }

    pub fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: &Event) -> Result<bool> {
        match event {
            Event::Selected { page: HOME, row: 0 } => {
                self.match_search("");
                menu.push(Page::new(SEARCH, "Search Props", self.rows(SEARCH)).with_search());
            }
            Event::Selected { page: HOME, row: 1 } => menu.push(Page::new(HISTORY, "Recent Props", self.rows(HISTORY))),
            Event::Selected { page: HOME, row: 2 } => {
                let last = SPAWNED.lock().last().copied();
                if let Some(h) = last {
                    remove(g, h)?;
                    SPAWNED.lock().pop();
                }
            }
            Event::Selected { page: HOME, row: 3 } => {
                let handles = SPAWNED.lock().clone();
                for h in handles {
                    if remove(g, h).is_ok() {
                        SPAWNED.lock().retain(|candidate| *candidate != h);
                    }
                }
            }
            Event::Selected { page: HOME, row } => {
                if let Some(&group) = self.groups.get(row.saturating_sub(4)) {
                    self.visible = self.available.iter().copied().filter(|p| p.group == group).collect();
                    menu.push(Page::new(GROUP, group, self.rows(GROUP)));
                }
            }
            Event::Search { page: SEARCH, text } => {
                self.match_search(text);
                if let Some(page) = menu.page_mut() {
                    page.set_rows(self.rows(SEARCH));
                }
            }
            Event::Selected {
                page: page @ (SEARCH | GROUP | HISTORY),
                row,
            } => {
                let list = if *page == HISTORY { &self.recent } else { &self.visible };
                if let Some(&entry) = list.get(*row) {
                    spawn(g, entry)?;
                    self.recent.retain(|p| p.model != entry.model);
                    self.recent.insert(0, entry);
                    self.recent.truncate(15);
                    if *page == HISTORY {
                        if let Some(page) = menu.page_mut() {
                            page.set_rows(self.rows(HISTORY));
                        }
                    }
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
