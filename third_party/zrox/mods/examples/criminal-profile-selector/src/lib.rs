//! Criminal Profile Selector: view, switch, and persist GTA VI's Criminal Profile (temperament),
//! Jason & Lucia's Relationship Level, and police/wanted notoriety settings.
//!
//! * **F6** (rebindable via `[keys] menu = "..."`) opens the in-game Criminal Profile Selector menu.
//! * Quick presets: *Clean Citizen*, *Street Hustler*, *Wanted Outlaw*, *Mastermind*,
//!   *Unhinged Psycho*, and *Custom*.
//! * Direct controls for every [`CriminalStatus`] tier, [`RelationshipLevel`] tier, wanted level,
//!   max wanted level, police ignore / never wanted, profile lock, and auto-apply on start.
//! * Persists chosen profile to `Store` (`mods\zrox_criminal_profile_selector\store.txt`) and can
//!   save defaults to `settings.toml`.
//! * Console commands: `criminal_status`, `criminal_preset`, and `relationship_level`.

#![cfg_attr(not(test), no_std)]
#![cfg_attr(test, allow(dead_code))]

extern crate alloc;

pub mod profile;

use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use profile::{
    criminal_status_slug, parse_criminal_status, parse_relationship_level, relationship_level_slug,
    PresetId, ProfileConfig, ProfileValues, MAX_WANTED,
};
use zrox::menu::{Event, Menu, MenuHandler, Page, Row};
use zrox::{Args, CriminalStatus, Error, Flow, Game, Key, Mod, RelationshipLevel, Result, TaskId};

/// Duration (ms) for HUD toast notifications.
const TOAST_MS: u32 = 4500;
/// Interval (ms) for re-applying locked story profile fields.
const LOCK_INTERVAL_MS: u64 = 2000;

// Store keys.
const STORE_PRESET: &str = "preset";
const STORE_CRIMINAL: &str = "criminal_status";
const STORE_RELATIONSHIP: &str = "relationship_level";
const STORE_WANTED: &str = "wanted_level";
const STORE_MAX_WANTED: &str = "max_wanted_level";
const STORE_IGNORED: &str = "ignored_by_police";
const STORE_LOCK: &str = "lock_profile";
const STORE_AUTO_APPLY: &str = "auto_apply";

// Menu page IDs.
const PAGE_MAIN: u32 = 0;
const PAGE_PRESETS: u32 = 1;
const PAGE_CRIMINAL: u32 = 2;
const PAGE_RELATIONSHIP: u32 = 3;
const PAGE_POLICE: u32 = 4;

// Main page row indices.
const MAIN_PRESETS: usize = 0;
const MAIN_CRIMINAL: usize = 1;
const MAIN_RELATIONSHIP: usize = 2;
const MAIN_POLICE: usize = 3;
const MAIN_LOCK: usize = 4;
const MAIN_AUTO_APPLY: usize = 5;
const MAIN_APPLY_NOW: usize = 6;
const MAIN_REFRESH: usize = 7;
const MAIN_SAVE_TOML: usize = 8;

// Police page row indices.
const POLICE_CLEAR: usize = 0;
const POLICE_WANTED_CYCLE: usize = 1;
const POLICE_MAX_WANTED_CYCLE: usize = 2;
const POLICE_IGNORED: usize = 3;
const POLICE_NEVER_WANTED: usize = 4;

struct Shared {
    config: ProfileConfig,
    /// Whether the user explicitly set `preset` or fields in TOML.
    has_toml_override: bool,
    /// Periodic lock task handle when `lock_profile` is enabled.
    lock_task: Option<TaskId>,
}

#[cfg(not(test))]
zrox::register!(register);

fn register(m: &mut Mod) {
    m.description("Inspect, switch, and persist criminal profile, relationship level, and police notoriety presets.");

    let (config, has_toml_override) = load_initial_config(m);
    let shared = Rc::new(RefCell::new(Shared {
        config,
        has_toml_override,
        lock_task: None,
    }));

    let st = shared.clone();
    m.on_start(move |g| {
        // Hydrate from persistent Store if no explicit TOML override was provided, or always
        // respect Store for in-game saved auto_apply/profile state when Store is populated.
        load_from_store(g, &st);

        let (auto_apply, lock_profile, cfg) = {
            let s = st.borrow();
            (s.config.auto_apply, s.config.lock_profile, s.config)
        };

        if auto_apply {
            match apply_profile(g, cfg.values, false) {
                Ok(report) => {
                    if lock_profile {
                        sync_lock_task(g, &st);
                    }
                    toast(g, &format!("Criminal Profile auto-applied: {} ({})", cfg.preset.label(), report));
                }
                Err(e) => {
                    zrox::log!("criminal-profile-selector: auto-apply on start failed: {e}");
                }
            }
        }
        Ok(())
    });

    m.menu(Key::F6, ProfileMenu { shared: shared.clone() });

    let st = shared.clone();
    m.unbound_action("apply_profile", move |g| {
        let cfg = st.borrow().config;
        let report = apply_profile(g, cfg.values, true)?;
        sync_lock_task(g, &st);
        persist_to_store(g, cfg);
        toast(g, &format!("Applied {}: {report}", cfg.preset.label()));
        Ok(())
    });

    let st = shared.clone();
    m.unbound_action("cycle_preset", move |g| {
        let next = {
            let mut s = st.borrow_mut();
            let p = s.config.preset.next_quick();
            s.config.select_preset(p);
            s.config
        };
        let report = apply_profile(g, next.values, true)?;
        sync_lock_task(g, &st);
        persist_to_store(g, next);
        toast(g, &format!("Preset: {} ({report})", next.preset.label()));
        Ok(())
    });

    let st = shared.clone();
    m.unbound_action("clear_wanted", move |g| {
        g.player()?.clear_wanted_level()?;
        {
            let mut s = st.borrow_mut();
            s.config.values.wanted_level = 0;
            s.config.sync_preset_tag();
        }
        let cfg = st.borrow().config;
        persist_to_store(g, cfg);
        toast(g, "Wanted level cleared");
        Ok(())
    });

    let st = shared.clone();
    m.command(
        "criminal_status",
        "[1-4|psycho|violent|hardened|professional]: show or set criminal status",
        move |g, args| {
            if let Some(arg) = args.str(0) {
                let status = parse_criminal_status(arg).ok_or(Error::InvalidArgument(
                    "expected 1-4 or psycho|violent|hardened|professional",
                ))?;
                g.set_criminal_status(status)?;
                let cfg = {
                    let mut s = st.borrow_mut();
                    s.config.values.criminal_status = status;
                    s.config.sync_preset_tag();
                    s.config
                };
                sync_lock_task(g, &st);
                persist_to_store(g, cfg);
                let msg = format!("Criminal status set to {}", status.label());
                toast(g, &msg);
                return Ok(Args::new().with(msg.as_str()));
            }

            let live = read_live_summary(g, &st.borrow().config);
            toast(g, &live);
            Ok(Args::new().with(live.as_str()))
        },
    );

    let st = shared.clone();
    m.command(
        "criminal_preset",
        "[list|clean_citizen|street_hustler|wanted_outlaw|mastermind|unhinged_psycho]: apply preset",
        move |g, args| {
            let Some(arg) = args.str(0) else {
                let names = PresetId::QUICK
                    .iter()
                    .map(|p| p.slug())
                    .collect::<Vec<_>>()
                    .join(", ");
                let msg = format!("Presets: {names}");
                return Ok(Args::new().with(msg.as_str()));
            };
            if arg.eq_ignore_ascii_case("list") {
                let names = PresetId::QUICK
                    .iter()
                    .map(|p| p.slug())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Ok(Args::new().with(format!("Presets: {names}").as_str()));
            }
            let preset = PresetId::parse(arg).ok_or(Error::InvalidArgument(
                "unknown preset (use clean_citizen, street_hustler, wanted_outlaw, mastermind, unhinged_psycho)",
            ))?;
            if preset == PresetId::Custom {
                return Err(Error::InvalidArgument("use criminal_status / menu to customize fields"));
            }
            let cfg = {
                let mut s = st.borrow_mut();
                s.config.select_preset(preset);
                s.config
            };
            let report = apply_profile(g, cfg.values, true)?;
            sync_lock_task(g, &st);
            persist_to_store(g, cfg);
            let msg = format!("Preset {}: {report}", preset.label());
            toast(g, &msg);
            Ok(Args::new().with(msg.as_str()))
        },
    );

    let st = shared.clone();
    m.command(
        "relationship_level",
        "[1-4|running_on_empty|not_so_hot|crazy_in_love|hot_together]: show or set relationship level",
        move |g, args| {
            if let Some(arg) = args.str(0) {
                let level = parse_relationship_level(arg).ok_or(Error::InvalidArgument(
                    "expected 1-4 or running_on_empty|not_so_hot|crazy_in_love|hot_together",
                ))?;
                g.set_relationship_level(level)?;
                let cfg = {
                    let mut s = st.borrow_mut();
                    s.config.values.relationship_level = level;
                    s.config.sync_preset_tag();
                    s.config
                };
                sync_lock_task(g, &st);
                persist_to_store(g, cfg);
                let msg = format!("Relationship level set to {}", level.label());
                toast(g, &msg);
                return Ok(Args::new().with(msg.as_str()));
            }

            let level = g
                .relationship_level()
                .map(|l| l.label().to_string())
                .unwrap_or_else(|_| String::from("unavailable"));
            let locked = g.is_relationship_locked().unwrap_or(false);
            let broken = g.is_relationship_broken().unwrap_or(false);
            let msg = format!(
                "Relationship: {level}{}{}",
                if locked { " [LOCKED]" } else { "" },
                if broken { " [BROKEN]" } else { "" }
            );
            toast(g, &msg);
            Ok(Args::new().with(msg.as_str()))
        },
    );
}

fn load_initial_config(m: &mut Mod) -> (ProfileConfig, bool) {
    let mut cfg = ProfileConfig::default();
    let mut has_override = false;

    if let Some(raw) = m.setting("preset") {
        if let Some(preset) = PresetId::parse(raw) {
            cfg.select_preset(preset);
            has_override = true;
        }
    }
    if let Some(raw) = m.setting("criminal_status") {
        if let Some(status) = parse_criminal_status(raw) {
            cfg.values.criminal_status = status;
            has_override = true;
        }
    }
    if let Some(raw) = m.setting("relationship_level") {
        if let Some(level) = parse_relationship_level(raw) {
            cfg.values.relationship_level = level;
            has_override = true;
        }
    }
    if let Some(w) = m.setting_u64("wanted_level") {
        cfg.values.wanted_level = (w as u32).min(MAX_WANTED);
        has_override = true;
    }
    if let Some(mw) = m.setting_u64("max_wanted_level") {
        cfg.values.max_wanted_level = (mw as u32).min(MAX_WANTED);
        has_override = true;
    }
    if let Some(ign) = m.setting_bool("ignored_by_police") {
        cfg.values.ignored_by_police = ign;
        has_override = true;
    }
    if let Some(auto) = m.setting_bool("auto_apply") {
        cfg.auto_apply = auto;
        has_override = true;
    }
    if let Some(lock) = m.setting_bool("lock_profile") {
        cfg.lock_profile = lock;
        has_override = true;
    }

    cfg.sync_preset_tag();
    (cfg, has_override)
}

fn load_from_store(g: &Game<'_>, st: &Rc<RefCell<Shared>>) {
    let has_toml_override = st.borrow().has_toml_override;
    if has_toml_override {
        return;
    }
    let store = g.store();
    if store.get(STORE_PRESET).is_none() && store.get(STORE_CRIMINAL).is_none() {
        return;
    }
    let mut s = st.borrow_mut();
    if let Some(raw) = store.get(STORE_PRESET) {
        if let Some(preset) = PresetId::parse(&raw) {
            s.config.select_preset(preset);
        }
    }
    if let Some(raw) = store.get(STORE_CRIMINAL) {
        if let Some(status) = parse_criminal_status(&raw) {
            s.config.values.criminal_status = status;
        }
    }
    if let Some(raw) = store.get(STORE_RELATIONSHIP) {
        if let Some(level) = parse_relationship_level(&raw) {
            s.config.values.relationship_level = level;
        }
    }
    if let Some(w) = store.get_i64(STORE_WANTED) {
        s.config.values.wanted_level = (w.clamp(0, MAX_WANTED as i64)) as u32;
    }
    if let Some(mw) = store.get_i64(STORE_MAX_WANTED) {
        s.config.values.max_wanted_level = (mw.clamp(0, MAX_WANTED as i64)) as u32;
    }
    if let Some(ign) = store.get_bool(STORE_IGNORED) {
        s.config.values.ignored_by_police = ign;
    }
    if let Some(lock) = store.get_bool(STORE_LOCK) {
        s.config.lock_profile = lock;
    }
    if let Some(auto) = store.get_bool(STORE_AUTO_APPLY) {
        s.config.auto_apply = auto;
    }
    s.config.sync_preset_tag();
}

fn persist_to_store(g: &Game<'_>, cfg: ProfileConfig) {
    let store = g.store();
    let _ = store.set(STORE_PRESET, cfg.preset.slug());
    let _ = store.set(STORE_CRIMINAL, criminal_status_slug(cfg.values.criminal_status));
    let _ = store.set(STORE_RELATIONSHIP, relationship_level_slug(cfg.values.relationship_level));
    let _ = store.set(STORE_WANTED, cfg.values.wanted_level);
    let _ = store.set(STORE_MAX_WANTED, cfg.values.max_wanted_level);
    let _ = store.set(STORE_IGNORED, cfg.values.ignored_by_police);
    let _ = store.set(STORE_LOCK, cfg.lock_profile);
    let _ = store.set(STORE_AUTO_APPLY, cfg.auto_apply);
}

fn persist_to_settings_toml(g: &Game<'_>, cfg: ProfileConfig) -> Result<()> {
    let settings = g.settings();
    settings.set("preset", cfg.preset.slug())?;
    settings.set("criminal_status", criminal_status_slug(cfg.values.criminal_status))?;
    settings.set("relationship_level", relationship_level_slug(cfg.values.relationship_level))?;
    settings.set("wanted_level", cfg.values.wanted_level)?;
    settings.set("max_wanted_level", cfg.values.max_wanted_level)?;
    settings.set("ignored_by_police", cfg.values.ignored_by_police)?;
    settings.set("lock_profile", cfg.lock_profile)?;
    settings.set("auto_apply", cfg.auto_apply)?;
    settings.save()
}

fn apply_profile(g: &Game<'_>, raw_values: ProfileValues, strict_story: bool) -> Result<String> {
    let values = raw_values.sanitize();
    let mut notes = Vec::new();

    match g.set_criminal_status(values.criminal_status) {
        Ok(()) => notes.push(format!("{}", values.criminal_status.label())),
        Err(e) if strict_story => return Err(e),
        Err(e) => {
            zrox::log!("criminal-profile-selector: set_criminal_status skipped: {e}");
            notes.push(String::from("Criminal: skipped"));
        }
    }

    match g.set_relationship_level(values.relationship_level) {
        Ok(()) => notes.push(format!("{}", values.relationship_level.label())),
        Err(Error::Refused(_)) => {
            zrox::log!("criminal-profile-selector: relationship locked/broken by story; kept existing");
            notes.push(String::from("Rel: story-locked"));
        }
        Err(e) if strict_story => return Err(e),
        Err(e) => {
            zrox::log!("criminal-profile-selector: set_relationship_level skipped: {e}");
            notes.push(String::from("Rel: skipped"));
        }
    }

    let me = g.player()?;
    if values.is_never_wanted() {
        me.never_wanted(true)?;
        notes.push(String::from("Never Wanted"));
    } else {
        // Turn off police ignore first if raising wanted level, then apply max, wanted, and ignore.
        let _ = me.set_ignored_by_police(false);
        g.set_max_wanted_level(values.max_wanted_level)?;
        if values.wanted_level == 0 {
            me.clear_wanted_level()?;
        } else {
            me.set_wanted_level(values.wanted_level)?;
        }
        let _ = me.set_ignored_by_police(values.ignored_by_police);
        notes.push(format!(
            "Wanted {}/{}{}",
            values.wanted_level,
            values.max_wanted_level,
            if values.ignored_by_police { " (ignored)" } else { "" }
        ));
    }

    Ok(notes.join(" | "))
}

fn sync_lock_task(g: &Game<'_>, st: &Rc<RefCell<Shared>>) {
    let old = st.borrow_mut().lock_task.take();
    if let Some(id) = old {
        g.cancel(id);
    }
    let (lock_on, criminal, relationship) = {
        let s = st.borrow();
        (
            s.config.lock_profile,
            s.config.values.criminal_status,
            s.config.values.relationship_level,
        )
    };
    if lock_on {
        let id = g.every(LOCK_INTERVAL_MS, move |g| {
            let _ = g.set_criminal_status(criminal);
            let _ = g.set_relationship_level(relationship);
            Ok(Flow::Continue)
        });
        st.borrow_mut().lock_task = Some(id);
    }
}

fn read_live_into_config(g: &Game<'_>, cfg: &mut ProfileConfig) {
    if let Ok(status) = g.criminal_status() {
        cfg.values.criminal_status = status;
    }
    if let Ok(rel) = g.relationship_level() {
        cfg.values.relationship_level = rel;
    }
    if let Ok(me) = g.player() {
        if let Ok(w) = me.wanted_level() {
            cfg.values.wanted_level = w.min(MAX_WANTED);
        }
        if let Ok(ign) = me.ignored_by_police() {
            cfg.values.ignored_by_police = ign;
        }
    }
    cfg.values.max_wanted_level = g.max_wanted_level().min(MAX_WANTED);
    cfg.sync_preset_tag();
}

fn read_live_summary(g: &Game<'_>, cfg: &ProfileConfig) -> String {
    let crim = g
        .criminal_status()
        .map(|s| s.label().to_string())
        .unwrap_or_else(|_| String::from("n/a"));
    let rel = g
        .relationship_level()
        .map(|r| r.label().to_string())
        .unwrap_or_else(|_| String::from("n/a"));
    let locked = g.is_relationship_locked().unwrap_or(false);
    let broken = g.is_relationship_broken().unwrap_or(false);
    let (wanted, ignored) = g
        .player()
        .ok()
        .map(|me| {
            (
                me.wanted_level().unwrap_or(0),
                me.ignored_by_police().unwrap_or(false),
            )
        })
        .unwrap_or((0, false));
    let max_wanted = g.max_wanted_level();
    format!(
        "Live: {crim} | {rel}{}{} | Wanted {wanted}/{max_wanted}{} | Preset: {}{}",
        if locked { " [locked]" } else { "" },
        if broken { " [broken]" } else { "" },
        if ignored { " (ignored)" } else { "" },
        cfg.preset.label(),
        if cfg.lock_profile { " [hold]" } else { "" }
    )
}

fn toast(g: &Game<'_>, msg: &str) {
    zrox::log!("criminal-profile-selector: {msg}");
    if g.help_text(msg, TOAST_MS).is_err() {
        let _ = g.notify(msg);
    }
}

// =================================================================================================
// In-game Menu
// =================================================================================================

struct ProfileMenu {
    shared: Rc<RefCell<Shared>>,
}

impl ProfileMenu {
    fn main_rows(&self, g: &Game<'_>) -> Vec<Row> {
        let cfg = self.shared.borrow().config;
        let live_crim = g
            .criminal_status()
            .map(|s| s.label())
            .unwrap_or(cfg.values.criminal_status.label());
        let live_rel = g
            .relationship_level()
            .map(|r| r.label())
            .unwrap_or(cfg.values.relationship_level.label());
        let rel_flag = if g.is_relationship_broken().unwrap_or(false) {
            " (broken)"
        } else if g.is_relationship_locked().unwrap_or(false) {
            " (locked)"
        } else {
            ""
        };
        let police_detail = if cfg.values.is_never_wanted() {
            String::from("Never Wanted")
        } else {
            format!(
                "{}/{} {}",
                cfg.values.wanted_level,
                cfg.values.max_wanted_level,
                if cfg.values.ignored_by_police { "Ign" } else { "Act" }
            )
        };

        vec![
            Row::submenu("Quick Presets")
                .detail(cfg.preset.label())
                .description(cfg.preset.description()),
            Row::submenu("Criminal Status")
                .detail(live_crim)
                .description("Select Jason & Lucia's Criminal Profile temperament tier (1/4 to 4/4)."),
            Row::submenu("Relationship Level")
                .detail(format!("{live_rel}{rel_flag}"))
                .description("Select Jason & Lucia's Relationship tier (1/4 to 4/4)."),
            Row::submenu("Wanted & Police")
                .detail(police_detail)
                .description("Configure wanted stars, max wanted cap, police ignore, and Never Wanted."),
            Row::toggle("Lock Profile", cfg.lock_profile)
                .description("Re-apply Criminal Status & Relationship Level every 2s so story/world events don't drift them."),
            Row::toggle("Auto-Apply on Start", cfg.auto_apply)
                .description("Automatically apply your saved profile when entering the world (default: OFF)."),
            Row::action("Apply Profile Now")
                .detail(cfg.preset.label())
                .description(cfg.summary()),
            Row::action("Refresh Live Status")
                .description("Read current live game values into this menu and show a HUD summary."),
            Row::action("Save as Default (TOML)")
                .description("Write current profile & toggles to mods/zrox_criminal_profile_selector/settings.toml."),
        ]
    }

    fn preset_rows(&self) -> Vec<Row> {
        let active = self.shared.borrow().config.preset;
        let mut rows: Vec<Row> = PresetId::QUICK
            .iter()
            .map(|&p| {
                Row::action(p.label())
                    .detail(if active == p { "active" } else { "" })
                    .description(p.description())
            })
            .collect();
        rows.push(
            Row::action("Capture Live as Custom")
                .detail(if active == PresetId::Custom { "custom" } else { "" })
                .description("Snapshot your current in-game temperament, relationship, and wanted settings."),
        );
        rows
    }

    fn criminal_rows(&self, g: &Game<'_>) -> Vec<Row> {
        let selected = self.shared.borrow().config.values.criminal_status;
        let live = g.criminal_status().ok();
        CriminalStatus::ALL
            .iter()
            .map(|&status| {
                let tag = match (live == Some(status), selected == status) {
                    (true, true) => "live",
                    (true, false) => "live (unsaved)",
                    (false, true) => "selected",
                    (false, false) => "",
                };
                Row::action(status.label())
                    .detail(tag)
                    .description("Sets Jason & Lucia's Criminal Profile temperament tier immediately.")
            })
            .collect()
    }

    fn relationship_rows(&self, g: &Game<'_>) -> Vec<Row> {
        let selected = self.shared.borrow().config.values.relationship_level;
        let live = g.relationship_level().ok();
        let locked = g.is_relationship_locked().unwrap_or(false);
        let broken = g.is_relationship_broken().unwrap_or(false);
        let note = if broken {
            "Story currently marks relationship as broken; changes may be refused."
        } else if locked {
            "Story currently locks relationship level; changes may be refused."
        } else {
            "Sets Jason & Lucia's relationship tier immediately."
        };
        RelationshipLevel::ALL
            .iter()
            .map(|&level| {
                let tag = match (live == Some(level), selected == level) {
                    (true, true) => "live",
                    (true, false) => "live (unsaved)",
                    (false, true) => "selected",
                    (false, false) => "",
                };
                Row::action(level.label()).detail(tag).description(note)
            })
            .collect()
    }

    fn police_rows(&self) -> Vec<Row> {
        let v = self.shared.borrow().config.values;
        vec![
            Row::action("Clear Wanted Level")
                .detail(format!("{}★", v.wanted_level))
                .description("Clears active wanted stars and police pursuit immediately."),
            Row::action("Wanted Level (cycle 0-6)")
                .detail(format!("{} / 6", v.wanted_level))
                .description("Cycle wanted stars from 0 to 6 and apply immediately."),
            Row::action("Max Wanted Cap (cycle 0-6)")
                .detail(format!("{} / 6", v.max_wanted_level))
                .description("Cycle the highest wanted level allowed by the game (0 = none)."),
            Row::toggle("Ignored by Police", v.ignored_by_police)
                .description("Police ignore your crimes (existing stars remain unless cleared)."),
            Row::toggle("Never Wanted", v.is_never_wanted())
                .description("Clears stars, sets max wanted to 0, and makes police ignore crimes."),
        ]
    }

    fn refresh_current_page(&self, g: &Game<'_>, menu: &mut Menu) {
        let Some(page_id) = menu.page().map(|p| p.id) else {
            return;
        };
        let rows = match page_id {
            PAGE_MAIN => self.main_rows(g),
            PAGE_PRESETS => self.preset_rows(),
            PAGE_CRIMINAL => self.criminal_rows(g),
            PAGE_RELATIONSHIP => self.relationship_rows(g),
            PAGE_POLICE => self.police_rows(),
            _ => return,
        };
        if let Some(p) = menu.page_mut() {
            p.set_rows(rows);
        }
    }
}

impl MenuHandler for ProfileMenu {
    fn open(&mut self, g: &Game<'_>) -> Result<Page> {
        Ok(Page::new(PAGE_MAIN, "Criminal Profile", self.main_rows(g)))
    }

    fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()> {
        match event {
            Event::Selected { page: PAGE_MAIN, row: MAIN_PRESETS } => {
                menu.push(Page::new(PAGE_PRESETS, "Quick Presets", self.preset_rows()));
            }
            Event::Selected { page: PAGE_MAIN, row: MAIN_CRIMINAL } => {
                menu.push(Page::new(PAGE_CRIMINAL, "Criminal Status", self.criminal_rows(g)));
            }
            Event::Selected { page: PAGE_MAIN, row: MAIN_RELATIONSHIP } => {
                menu.push(Page::new(PAGE_RELATIONSHIP, "Relationship Level", self.relationship_rows(g)));
            }
            Event::Selected { page: PAGE_MAIN, row: MAIN_POLICE } => {
                menu.push(Page::new(PAGE_POLICE, "Wanted & Police", self.police_rows()));
            }
            Event::Toggled { page: PAGE_MAIN, row: MAIN_LOCK, on } => {
                let cfg = {
                    let mut s = self.shared.borrow_mut();
                    s.config.lock_profile = on;
                    s.config
                };
                sync_lock_task(g, &self.shared);
                persist_to_store(g, cfg);
                toast(g, if on { "Profile lock: ON (re-applying every 2s)" } else { "Profile lock: OFF" });
            }
            Event::Toggled { page: PAGE_MAIN, row: MAIN_AUTO_APPLY, on } => {
                let cfg = {
                    let mut s = self.shared.borrow_mut();
                    s.config.auto_apply = on;
                    s.config
                };
                persist_to_store(g, cfg);
                toast(g, if on { "Auto-apply on start: ON" } else { "Auto-apply on start: OFF" });
            }
            Event::Selected { page: PAGE_MAIN, row: MAIN_APPLY_NOW } => {
                let cfg = self.shared.borrow().config;
                let report = apply_profile(g, cfg.values, false)?;
                sync_lock_task(g, &self.shared);
                persist_to_store(g, cfg);
                self.refresh_current_page(g, menu);
                toast(g, &format!("Applied {}: {report}", cfg.preset.label()));
            }
            Event::Selected { page: PAGE_MAIN, row: MAIN_REFRESH } => {
                {
                    let mut s = self.shared.borrow_mut();
                    read_live_into_config(g, &mut s.config);
                }
                let summary = read_live_summary(g, &self.shared.borrow().config);
                self.refresh_current_page(g, menu);
                toast(g, &summary);
            }
            Event::Selected { page: PAGE_MAIN, row: MAIN_SAVE_TOML } => {
                let cfg = self.shared.borrow().config;
                persist_to_store(g, cfg);
                persist_to_settings_toml(g, cfg)?;
                toast(g, &format!("Saved default profile: {}", cfg.preset.label()));
            }

            Event::Selected { page: PAGE_PRESETS, row } => {
                if let Some(&preset) = PresetId::QUICK.get(row) {
                    let cfg = {
                        let mut s = self.shared.borrow_mut();
                        s.config.select_preset(preset);
                        s.config
                    };
                    let report = apply_profile(g, cfg.values, false)?;
                    sync_lock_task(g, &self.shared);
                    persist_to_store(g, cfg);
                    self.refresh_current_page(g, menu);
                    toast(g, &format!("Preset {}: {report}", preset.label()));
                } else {
                    let cfg = {
                        let mut s = self.shared.borrow_mut();
                        read_live_into_config(g, &mut s.config);
                        s.config.preset = PresetId::Custom;
                        s.config
                    };
                    persist_to_store(g, cfg);
                    self.refresh_current_page(g, menu);
                    toast(g, &format!("Captured live state: {}", cfg.summary()));
                }
            }

            Event::Selected { page: PAGE_CRIMINAL, row } => {
                if let Some(&status) = CriminalStatus::ALL.get(row) {
                    g.set_criminal_status(status)?;
                    let cfg = {
                        let mut s = self.shared.borrow_mut();
                        s.config.values.criminal_status = status;
                        s.config.sync_preset_tag();
                        s.config
                    };
                    sync_lock_task(g, &self.shared);
                    persist_to_store(g, cfg);
                    self.refresh_current_page(g, menu);
                    toast(g, &format!("Criminal Status: {}", status.label()));
                }
            }

            Event::Selected { page: PAGE_RELATIONSHIP, row } => {
                if let Some(&level) = RelationshipLevel::ALL.get(row) {
                    g.set_relationship_level(level)?;
                    let cfg = {
                        let mut s = self.shared.borrow_mut();
                        s.config.values.relationship_level = level;
                        s.config.sync_preset_tag();
                        s.config
                    };
                    sync_lock_task(g, &self.shared);
                    persist_to_store(g, cfg);
                    self.refresh_current_page(g, menu);
                    toast(g, &format!("Relationship Level: {}", level.label()));
                }
            }

            Event::Selected { page: PAGE_POLICE, row: POLICE_CLEAR } => {
                g.player()?.clear_wanted_level()?;
                let cfg = {
                    let mut s = self.shared.borrow_mut();
                    s.config.values.wanted_level = 0;
                    s.config.sync_preset_tag();
                    s.config
                };
                persist_to_store(g, cfg);
                self.refresh_current_page(g, menu);
                toast(g, "Wanted level cleared");
            }
            Event::Selected { page: PAGE_POLICE, row: POLICE_WANTED_CYCLE } => {
                let next_wanted = {
                    let mut s = self.shared.borrow_mut();
                    let w = (s.config.values.wanted_level + 1) % (MAX_WANTED + 1);
                    s.config.values.wanted_level = w;
                    if w > s.config.values.max_wanted_level {
                        s.config.values.max_wanted_level = w;
                    }
                    if w > 0 {
                        s.config.values.ignored_by_police = false;
                    }
                    s.config.sync_preset_tag();
                    w
                };
                let cfg = self.shared.borrow().config;
                let me = g.player()?;
                let _ = me.set_ignored_by_police(cfg.values.ignored_by_police);
                g.set_max_wanted_level(cfg.values.max_wanted_level)?;
                if next_wanted == 0 {
                    me.clear_wanted_level()?;
                } else {
                    me.set_wanted_level(next_wanted)?;
                }
                persist_to_store(g, cfg);
                self.refresh_current_page(g, menu);
                toast(g, &format!("Wanted level: {next_wanted}/{}", cfg.values.max_wanted_level));
            }
            Event::Selected { page: PAGE_POLICE, row: POLICE_MAX_WANTED_CYCLE } => {
                let next_max = {
                    let mut s = self.shared.borrow_mut();
                    let m = (s.config.values.max_wanted_level + 1) % (MAX_WANTED + 1);
                    s.config.values.max_wanted_level = m;
                    if s.config.values.wanted_level > m {
                        s.config.values.wanted_level = m;
                    }
                    s.config.sync_preset_tag();
                    m
                };
                let cfg = self.shared.borrow().config;
                g.set_max_wanted_level(next_max)?;
                if cfg.values.wanted_level == 0 {
                    let _ = g.player()?.clear_wanted_level();
                } else {
                    let _ = g.player()?.set_wanted_level(cfg.values.wanted_level);
                }
                persist_to_store(g, cfg);
                self.refresh_current_page(g, menu);
                toast(g, &format!("Max wanted cap: {next_max}"));
            }
            Event::Toggled { page: PAGE_POLICE, row: POLICE_IGNORED, on } => {
                g.player()?.set_ignored_by_police(on)?;
                let cfg = {
                    let mut s = self.shared.borrow_mut();
                    s.config.values.ignored_by_police = on;
                    s.config.sync_preset_tag();
                    s.config
                };
                persist_to_store(g, cfg);
                self.refresh_current_page(g, menu);
                toast(g, if on { "Police ignore crimes: ON" } else { "Police ignore crimes: OFF" });
            }
            Event::Toggled { page: PAGE_POLICE, row: POLICE_NEVER_WANTED, on } => {
                g.player()?.never_wanted(on)?;
                let cfg = {
                    let mut s = self.shared.borrow_mut();
                    if on {
                        s.config.values.wanted_level = 0;
                        s.config.values.max_wanted_level = 0;
                        s.config.values.ignored_by_police = true;
                    } else {
                        s.config.values.max_wanted_level = MAX_WANTED;
                        s.config.values.ignored_by_police = false;
                    }
                    s.config.sync_preset_tag();
                    s.config
                };
                persist_to_store(g, cfg);
                self.refresh_current_page(g, menu);
                toast(g, if on { "Never Wanted: ON" } else { "Never Wanted: OFF" });
            }
            _ => {}
        }
        Ok(())
    }
}
