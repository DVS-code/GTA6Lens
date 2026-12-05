//! Unlimited Weapons: an example Z-ROX mod for GTA VI.
//!
//! Features:
//! * **Give All Weapons** (`Ctrl+F7` or menu): grants every carryable weapon in the game catalog
//!   with maximum ammo.
//! * **Unlimited Ammo & No Reload** (`Shift+F7` or menu, defaults OFF): enables native infinite
//!   ammo, optionally keeps the held clip filled, and periodically refills newly picked-up weapons.
//! * **Instant Loadout Switching** (`Alt+F7` quick-cycle or menu): switch between named presets
//!   (*Street*, *Assault*, *Sniper*, *Heavy / Explosives*, *All Weapons*) or 3 persistent custom
//!   loadout slots saved to `Store`.
//! * **Console Commands**: `give_all_weapons`, `infinite_ammo`, and `loadout_preset`.
//!
//! | Action                 | Default  | What it does                                               |
//! |------------------------|----------|------------------------------------------------------------|
//! | `menu`                 | F7       | Opens the Unlimited Weapons overlay menu.                  |
//! | `give_all_weapons`     | Ctrl+F7  | Grants every carryable weapon in the catalog + max ammo.   |
//! | `toggle_infinite_ammo` | Shift+F7 | Toggles Unlimited Ammo (infinite ammo + periodic refill).  |
//! | `cycle_loadout`        | Alt+F7   | Quick-cycles through built-in & saved loadout presets.     |
//! | `refill_ammo`          | none     | One-shot refill of all owned weapons and current clip.     |

#![cfg_attr(not(test), no_std)]
#![cfg_attr(test, allow(dead_code))]

extern crate alloc;

mod presets;

use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use presets::{
    clamp_refill_interval, custom_slot_key, decode_custom_loadout, encode_custom_loadout,
    is_real_weapon, next_cycle_loadout, select_preset_weapons, BuiltinPreset, LoadoutId,
    CUSTOM_SLOTS,
};
use zrox::menu::{Event, Menu, MenuHandler, Page, Row};
use zrox::{catalog, Args, Chord, Error, Flow, Game, Key, Mod, Result, TaskId, Weapon, WeaponModel};

/// Default fallback ammo count when `max_ammo` is unavailable for a weapon.
const DEFAULT_AMMO: u32 = 9999;
/// Default periodic refill cadence while Unlimited Ammo is active.
const DEFAULT_REFILL_INTERVAL_MS: u64 = 1000;

#[cfg(not(test))]
zrox::register!(register);

/// Runtime state shared across actions, the menu, timers, and console commands.
struct State {
    /// Whether Unlimited Ammo is currently active (safe default: false unless enabled in TOML).
    infinite_ammo: bool,
    /// Whether to keep the active weapon's clip filled during periodic refills.
    auto_fill_clip: bool,
    /// Periodic refill cadence in milliseconds.
    refill_interval_ms: u64,
    /// Fallback ammo rounds when `max_ammo` is unavailable.
    default_ammo: u32,
    /// Active periodic refill timer handle.
    refill_task: Option<TaskId>,
    /// Active loadout switch sequence handle (cancelled if another switch starts).
    loadout_task: Option<TaskId>,
    /// Most recently applied loadout (used by quick-cycle).
    active_loadout: Option<LoadoutId>,
}

impl State {
    fn new(
        infinite_ammo: bool,
        auto_fill_clip: bool,
        refill_interval_ms: u64,
        default_ammo: u32,
    ) -> Self {
        Self {
            infinite_ammo,
            auto_fill_clip,
            refill_interval_ms: clamp_refill_interval(refill_interval_ms),
            default_ammo,
            refill_task: None,
            loadout_task: None,
            active_loadout: None,
        }
    }
}

/// Logs `msg` and shows a HUD toast notification.
fn say(g: &Game<'_>, msg: &str) -> Result<()> {
    zrox::log!("unlimited-weapons: {msg}");
    g.notify(msg)
}

/// Tops up every owned weapon to its maximum ammo and optionally fills the held clip.
fn refill_owned_weapons(g: &Game<'_>, fill_clip: bool) -> Result<u32> {
    let me = g.player()?;
    let mut refilled = 0u32;
    for entry in g.weapons() {
        let w = entry.weapon;
        if !is_real_weapon(w) || !me.has_weapon(w).unwrap_or(false) {
            continue;
        }
        if let (Ok(max), Ok(Some(_))) = (me.max_ammo(w), me.ammo_type(w)) {
            let have = me.ammo(w).unwrap_or(0);
            if have < max {
                let _ = me.set_ammo(w, max);
                refilled += 1;
            }
        }
    }
    if fill_clip {
        if let Ok(Some(held)) = me.weapon_in_hand() {
            let _ = me.fill_clip(held);
        }
    }
    Ok(refilled)
}

/// Grants every carryable weapon in the game catalog and schedules a follow-up max-ammo top-up.
fn give_all_weapons(g: &Game<'_>, state: &Rc<RefCell<State>>) -> Result<u32> {
    let me = g.player()?;
    let fallback_ammo = state.borrow().default_ammo;
    let catalog = g.weapons();
    let mut granted = 0u32;
    let mut total_carryable = 0u32;

    for entry in &catalog {
        let w = entry.weapon;
        if !is_real_weapon(w) {
            continue;
        }
        let already_has = me.has_weapon(w).unwrap_or(false);
        let can_take = already_has || me.can_take_weapon(w).unwrap_or(false);
        if !can_take {
            continue;
        }
        total_carryable += 1;
        let rounds = me.max_ammo(w).unwrap_or(fallback_ammo).max(1);
        if !already_has {
            if me.give_weapon(w, rounds).is_ok() {
                granted += 1;
            }
        } else if let Ok(Some(_)) = me.ammo_type(w) {
            let _ = me.set_ammo(w, rounds);
        }
    }

    // Weapons added via `give_weapon` settle into the inventory asynchronously; top up ammo and
    // clip shortly afterward so every newly granted weapon starts at full capacity.
    g.after(450, |g| {
        let _ = refill_owned_weapons(g, true);
        Ok(())
    });

    state.borrow_mut().active_loadout = Some(LoadoutId::Builtin(BuiltinPreset::All));
    say(
        g,
        &format!("All weapons ready ({total_carryable} total, +{granted} new) with max ammo"),
    )?;
    Ok(total_carryable)
}

/// Enables or disables Unlimited Ammo (engine infinite ammo + periodic refill timer).
fn set_unlimited_ammo(g: &Game<'_>, state: &Rc<RefCell<State>>, on: bool, announce: bool) -> Result<()> {
    let me = g.player()?;
    me.set_infinite_ammo(on)?;

    let (old_task, interval_ms, auto_fill) = {
        let mut s = state.borrow_mut();
        s.infinite_ammo = on;
        (s.refill_task.take(), s.refill_interval_ms, s.auto_fill_clip)
    };
    if let Some(id) = old_task {
        g.cancel(id);
    }

    if on {
        let _ = refill_owned_weapons(g, auto_fill);
        let st = state.clone();
        let task = g.every(interval_ms, move |g| {
            let (active, fill_clip) = {
                let s = st.borrow();
                (s.infinite_ammo, s.auto_fill_clip)
            };
            if !active {
                return Ok(Flow::Stop);
            }
            if let Ok(me) = g.player() {
                if !me.has_infinite_ammo() {
                    let _ = me.set_infinite_ammo(true);
                }
                let _ = refill_owned_weapons(g, fill_clip);
            }
            Ok(Flow::Continue)
        });
        state.borrow_mut().refill_task = Some(task);
    }

    if announce {
        let status = if on {
            if auto_fill {
                "ON (no reload + auto-refill)"
            } else {
                "ON (auto-refill)"
            }
        } else {
            "OFF"
        };
        say(g, &format!("Unlimited Ammo: {status}"))?;
    }
    Ok(())
}

/// Saves the player's currently carried weapons & ammo into persistent custom slot `slot`.
fn save_custom_slot(g: &Game<'_>, slot: usize) -> Result<usize> {
    if slot >= CUSTOM_SLOTS {
        return Err(Error::InvalidArgument("custom slot must be 1..=3"));
    }
    let me = g.player()?;
    let mut kit = Vec::new();
    for entry in g.weapons() {
        let w = entry.weapon;
        if is_real_weapon(w) && me.has_weapon(w).unwrap_or(false) {
            let ammo = me.ammo(w).unwrap_or(0);
            kit.push((w, ammo));
        }
    }
    let count = kit.len();
    let encoded = encode_custom_loadout(&kit);
    g.store().set(&custom_slot_key(slot), &encoded)?;
    say(g, &format!("Saved Custom {} ({count} weapons)", slot + 1))?;
    Ok(count)
}

/// Reads a saved custom loadout slot from persistent `Store`.
fn load_custom_slot(g: &Game<'_>, slot: usize) -> Vec<(Weapon, u32)> {
    if slot >= CUSTOM_SLOTS {
        return Vec::new();
    }
    g.store()
        .get(&custom_slot_key(slot))
        .map(|raw| decode_custom_loadout(&raw))
        .unwrap_or_default()
}

/// Returns which custom slots currently have at least one weapon saved.
fn populated_custom_slots(g: &Game<'_>) -> [bool; CUSTOM_SLOTS] {
    let mut flags = [false; CUSTOM_SLOTS];
    for (i, flag) in flags.iter_mut().enumerate() {
        *flag = !load_custom_slot(g, i).is_empty();
    }
    flags
}

/// Applies either a built-in preset or a saved custom loadout slot.
fn apply_loadout(g: &Game<'_>, state: &Rc<RefCell<State>>, id: LoadoutId) -> Result<()> {
    if let LoadoutId::Builtin(BuiltinPreset::All) = id {
        if let Some(prev) = state.borrow_mut().loadout_task.take() {
            g.cancel(prev);
        }
        give_all_weapons(g, state)?;
        return Ok(());
    }

    let (label, target_kit): (String, Vec<(Weapon, Option<u32>)>) = match id {
        LoadoutId::Builtin(preset) => {
            let catalog = g.weapons();
            let weapons = select_preset_weapons(&catalog, preset);
            let kit = weapons.into_iter().map(|w| (w, None)).collect();
            (String::from(preset.label()), kit)
        }
        LoadoutId::Custom(slot) => {
            let saved = load_custom_slot(g, slot);
            if saved.is_empty() {
                say(g, &format!("Custom {} is empty (save your current weapons first)", slot + 1))?;
                return Ok(());
            }
            let kit = saved.into_iter().map(|(w, a)| (w, Some(a))).collect();
            (id.label(), kit)
        }
    };

    if target_kit.is_empty() {
        say(g, &format!("Loadout {label}: no matching weapons in catalog"))?;
        return Ok(());
    }

    // Cancel any in-flight loadout switch so rapid cycling stays clean.
    if let Some(prev) = state.borrow_mut().loadout_task.take() {
        g.cancel(prev);
    }

    let fallback_ammo = state.borrow().default_ammo;
    let infinite_on = state.borrow().infinite_ammo;
    g.player()?.remove_all_weapons()?;

    let k_give = target_kit.clone();
    let k_wait = target_kit.clone();
    let k_ammo = target_kit;
    let label_done = label.clone();
    let st_done = state.clone();

    let task = g
        .sequence("switch loadout")
        .until(2500, |g| {
            g.player().is_ok_and(|p| {
                g.weapons()
                    .iter()
                    .all(|w| !is_real_weapon(w.weapon) || p.has_weapon(w.weapon) == Ok(false))
            })
        })
        .then(move |g| {
            let me = g.player()?;
            // Give in reverse so the first weapon in the loadout is drawn into hand.
            for &(w, saved_ammo) in k_give.iter().rev() {
                let rounds = if infinite_on {
                    me.max_ammo(w).unwrap_or(fallback_ammo).max(1)
                } else {
                    saved_ammo
                        .or_else(|| me.max_ammo(w).ok())
                        .unwrap_or(fallback_ammo)
                        .max(1)
                };
                let _ = me.give_weapon(w, rounds);
            }
            Ok(())
        })
        .until(2500, move |g| {
            g.player().is_ok_and(|p| {
                k_wait
                    .iter()
                    .all(|&(w, _)| p.has_weapon(w).unwrap_or(false) || !p.can_take_weapon(w).unwrap_or(false))
            })
        })
        .then(move |g| {
            let me = g.player()?;
            let mut equipped = 0u32;
            for &(w, saved_ammo) in &k_ammo {
                if !me.has_weapon(w).unwrap_or(false) {
                    continue;
                }
                equipped += 1;
                if let Ok(Some(_)) = me.ammo_type(w) {
                    let target_rounds = if infinite_on {
                        me.max_ammo(w).unwrap_or(fallback_ammo)
                    } else {
                        saved_ammo.or_else(|| me.max_ammo(w).ok()).unwrap_or(fallback_ammo)
                    };
                    let _ = me.set_ammo(w, target_rounds);
                }
            }
            if let Ok(Some(held)) = me.weapon_in_hand() {
                let _ = me.fill_clip(held);
            }
            st_done.borrow_mut().active_loadout = Some(id);
            say(g, &format!("Loadout: {label_done} ({equipped} weapons)"))
        })
        .start();

    state.borrow_mut().loadout_task = Some(task);
    Ok(())
}

/// Cycles to the next built-in or populated custom loadout.
fn cycle_loadout(g: &Game<'_>, state: &Rc<RefCell<State>>) -> Result<()> {
    let current = state.borrow().active_loadout;
    let populated = populated_custom_slots(g);
    let next = next_cycle_loadout(current, &populated);
    apply_loadout(g, state, next)
}

// --- Registration ----------------------------------------------------------------------------------

fn register(m: &mut Mod) {
    m.author("Z-ROX")
        .description("Give all weapons, toggle unlimited ammo / no reload, and switch loadouts instantly");

    // Safe defaults: infinite ammo and startup weapon grants are OFF unless configured in TOML.
    let start_infinite_ammo = m.setting_bool("infinite_ammo").unwrap_or(false);
    let auto_fill_clip = m.setting_bool("auto_fill_clip").unwrap_or(true);
    let give_all_on_start = m.setting_bool("give_all_on_start").unwrap_or(false);
    let default_preset = m.setting("default_preset").and_then(LoadoutId::parse);
    let refill_interval_ms = m
        .setting_u64("refill_interval_ms")
        .unwrap_or(DEFAULT_REFILL_INTERVAL_MS);
    let default_ammo = m
        .setting_u64("default_ammo")
        .map_or(DEFAULT_AMMO, |v| v.clamp(1, 99_999) as u32);

    let state = Rc::new(RefCell::new(State::new(
        false,
        auto_fill_clip,
        refill_interval_ms,
        default_ammo,
    )));

    // Apply optional TOML startup settings once the player enters the world.
    if start_infinite_ammo || give_all_on_start || default_preset.is_some() {
        let st = state.clone();
        m.on_start(move |g| {
            if start_infinite_ammo {
                let _ = set_unlimited_ammo(g, &st, true, true);
            }
            if give_all_on_start {
                let _ = give_all_weapons(g, &st);
            } else if let Some(preset) = default_preset {
                let _ = apply_loadout(g, &st, preset);
            }
            Ok(())
        });
    }

    // Menu (F7)
    m.menu(Key::F7, WeaponsMenu::new(state.clone()));

    // Hotkey actions
    let st = state.clone();
    m.action("give_all_weapons", Chord::new(Key::F7).ctrl(), move |g| {
        give_all_weapons(g, &st)?;
        Ok(())
    });

    let st = state.clone();
    m.action("toggle_infinite_ammo", Chord::new(Key::F7).shift(), move |g| {
        let next = !st.borrow().infinite_ammo;
        set_unlimited_ammo(g, &st, next, true)
    });

    let st = state.clone();
    m.action("cycle_loadout", Chord::new(Key::F7).alt(), move |g| {
        cycle_loadout(g, &st)
    });

    m.unbound_action("refill_ammo", |g| {
        let n = refill_owned_weapons(g, true)?;
        say(g, &format!("Refilled ammo ({n} weapons topped up) & filled clip"))
    });

    // Console commands (accessible from any Z-ROX console mod, e.g. F2)
    let st = state.clone();
    m.command(
        "give_all_weapons",
        "grant every carryable weapon in the game catalog with max ammo",
        move |g, _| {
            let n = give_all_weapons(g, &st)?;
            Ok(Args::new().with(format!("{n} weapons granted")))
        },
    );

    let st = state.clone();
    m.command(
        "infinite_ammo",
        "[on|off|toggle]: toggle or set unlimited ammo and auto-refill",
        move |g, a| {
            let target = match a.str(0).map(|s| s.trim().to_ascii_lowercase()) {
                None => !st.borrow().infinite_ammo,
                Some(s) if s == "on" || s == "1" || s == "true" => true,
                Some(s) if s == "off" || s == "0" || s == "false" => false,
                Some(s) if s == "toggle" => !st.borrow().infinite_ammo,
                Some(_) => return Err(Error::InvalidArgument("usage: infinite_ammo [on|off|toggle]")),
            };
            set_unlimited_ammo(g, &st, target, true)?;
            Ok(Args::new().with(if target { "on" } else { "off" }))
        },
    );

    let st = state.clone();
    m.command(
        "loadout_preset",
        "<street|assault|sniper|heavy|all|custom1..3|next|list|save1..3>: switch or save loadouts",
        move |g, a| {
            let arg = a.str(0).unwrap_or("list").trim().to_ascii_lowercase();
            match arg.as_str() {
                "list" => Ok(Args::new().with("presets: street, assault, sniper, heavy, all, custom1..3")),
                "next" => {
                    cycle_loadout(g, &st)?;
                    Ok(Args::new().with("cycled loadout"))
                }
                "save1" | "save_1" => {
                    let n = save_custom_slot(g, 0)?;
                    Ok(Args::new().with(format!("saved custom1 ({n} weapons)")))
                }
                "save2" | "save_2" => {
                    let n = save_custom_slot(g, 1)?;
                    Ok(Args::new().with(format!("saved custom2 ({n} weapons)")))
                }
                "save3" | "save_3" => {
                    let n = save_custom_slot(g, 2)?;
                    Ok(Args::new().with(format!("saved custom3 ({n} weapons)")))
                }
                other => {
                    let id = LoadoutId::parse(other).ok_or(Error::InvalidArgument(
                        "unknown preset (use: street, assault, sniper, heavy, all, custom1..3, next, save1..3)",
                    ))?;
                    apply_loadout(g, &st, id)?;
                    Ok(Args::new().with(format!("switching to {}", id.label())))
                }
            }
        },
    );
}

// --- In-Game Menu ----------------------------------------------------------------------------------

const PAGE_MAIN: u32 = 0;
const PAGE_LOADOUTS: u32 = 1;
const PAGE_SAVE_CUSTOM: u32 = 2;
const PAGE_BROWSE: u32 = 3;

const MAIN_GIVE_ALL: usize = 0;
const MAIN_INFINITE_AMMO: usize = 1;
const MAIN_AUTO_FILL_CLIP: usize = 2;
const MAIN_REFILL_NOW: usize = 3;
const MAIN_LOADOUTS: usize = 4;
const MAIN_QUICK_CYCLE: usize = 5;
const MAIN_SAVE_CUSTOM: usize = 6;
const MAIN_BROWSE: usize = 7;
const MAIN_STRIP_ALL: usize = 8;

struct WeaponsMenu {
    state: Rc<RefCell<State>>,
    all_weapons: Vec<WeaponModel>,
    listed_weapons: Vec<Weapon>,
}

impl WeaponsMenu {
    fn new(state: Rc<RefCell<State>>) -> Self {
        Self {
            state,
            all_weapons: Vec::new(),
            listed_weapons: Vec::new(),
        }
    }

    fn main_page(&self) -> Page {
        let (inf_on, fill_clip, active_name) = {
            let s = self.state.borrow();
            let name = s
                .active_loadout
                .map_or_else(|| String::from("None"), |id| id.label());
            (s.infinite_ammo, s.auto_fill_clip, name)
        };
        Page::new(
            PAGE_MAIN,
            "Unlimited Weapons",
            alloc::vec![
                Row::action("Give All Weapons")
                    .detail("Ctrl+F7")
                    .description("Adds every carryable weapon in the game catalog with max ammo."),
                Row::toggle("Unlimited Ammo", inf_on)
                    .description("Infinite ammo + periodic refill so newly picked-up weapons stay topped up."),
                Row::toggle("Auto-Fill Clip (No Reload)", fill_clip)
                    .description("Keeps the held weapon's clip full while Unlimited Ammo is active."),
                Row::action("Refill All Ammo & Clip")
                    .description("One-shot top-up of every weapon you carry and your current clip."),
                Row::submenu("Loadout Presets")
                    .detail(active_name)
                    .description("Instantly switch between Street, Assault, Sniper, Heavy, All, or Custom slots."),
                Row::action("Quick-Cycle Loadout")
                    .detail("Alt+F7")
                    .description("Switch to the next built-in or saved custom loadout."),
                Row::submenu("Save Current Loadout")
                    .description("Save your carried weapons and ammo into persistent Custom Slots 1-3."),
                Row::submenu("Browse All Weapons")
                    .description("Search the entire weapon catalog and grab any individual weapon."),
                Row::action("Strip All Weapons")
                    .description("Removes all weapons from your weapon wheel."),
            ],
        )
    }

    fn loadouts_page(&self, g: &Game<'_>) -> Page {
        let active = self.state.borrow().active_loadout;
        let mut rows = Vec::with_capacity(BuiltinPreset::ALL.len() + CUSTOM_SLOTS);
        for preset in BuiltinPreset::ALL {
            let id = LoadoutId::Builtin(preset);
            rows.push(
                Row::action(preset.label())
                    .detail(if active == Some(id) { "active" } else { preset.id() })
                    .description(preset.description()),
            );
        }
        for slot in 0..CUSTOM_SLOTS {
            let id = LoadoutId::Custom(slot);
            let kit = load_custom_slot(g, slot);
            let detail = if active == Some(id) {
                String::from("active")
            } else if kit.is_empty() {
                String::from("empty")
            } else {
                format!("{} weapons", kit.len())
            };
            rows.push(
                Row::action(format!("Custom Slot {}", slot + 1))
                    .detail(detail)
                    .description("Load your saved custom weapon loadout from disk."),
            );
        }
        Page::new(PAGE_LOADOUTS, "Loadout Presets", rows)
    }

    fn save_custom_page(&self, g: &Game<'_>) -> Page {
        let mut rows = Vec::with_capacity(CUSTOM_SLOTS);
        for slot in 0..CUSTOM_SLOTS {
            let kit = load_custom_slot(g, slot);
            let detail = if kit.is_empty() {
                String::from("empty")
            } else {
                format!("{} saved", kit.len())
            };
            rows.push(
                Row::action(format!("Save to Custom Slot {}", slot + 1))
                    .detail(detail)
                    .description("Overwrites this slot with your currently carried weapons and ammo."),
            );
        }
        Page::new(PAGE_SAVE_CUSTOM, "Save Current Loadout", rows)
    }

    fn list_weapons(&mut self, query: &str) -> Vec<Row> {
        let found = catalog::search_weapons(&self.all_weapons, query);
        self.listed_weapons = found.iter().map(|w| w.weapon).collect();
        found
            .into_iter()
            .map(|w| Row::action(w.label()).detail(w.group.clone()))
            .collect()
    }
}

impl MenuHandler for WeaponsMenu {
    fn open(&mut self, _g: &Game<'_>) -> Result<Page> {
        Ok(self.main_page())
    }

    fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()> {
        match event {
            Event::Selected { page: PAGE_MAIN, row } => match row {
                MAIN_GIVE_ALL => {
                    give_all_weapons(g, &self.state)?;
                }
                MAIN_REFILL_NOW => {
                    let n = refill_owned_weapons(g, true)?;
                    say(g, &format!("Refilled ammo ({n} weapons topped up) & filled clip"))?;
                }
                MAIN_LOADOUTS => {
                    menu.push(self.loadouts_page(g));
                }
                MAIN_QUICK_CYCLE => {
                    cycle_loadout(g, &self.state)?;
                }
                MAIN_SAVE_CUSTOM => {
                    menu.push(self.save_custom_page(g));
                }
                MAIN_BROWSE => {
                    let me = g.player()?;
                    self.all_weapons = g
                        .weapons()
                        .into_iter()
                        .filter(|w| {
                            is_real_weapon(w.weapon)
                                && (me.can_take_weapon(w.weapon).unwrap_or(false)
                                    || me.has_weapon(w.weapon).unwrap_or(false))
                        })
                        .collect();
                    let rows = self.list_weapons("");
                    menu.push(Page::new(PAGE_BROWSE, "Browse All Weapons", rows).with_search());
                }
                MAIN_STRIP_ALL => {
                    let n = g.player()?.remove_all_weapons()?;
                    self.state.borrow_mut().active_loadout = None;
                    say(g, &format!("Removed {n} weapons"))?;
                }
                _ => {}
            },
            Event::Toggled { page: PAGE_MAIN, row: MAIN_INFINITE_AMMO, on } => {
                set_unlimited_ammo(g, &self.state, on, true)?;
            }
            Event::Toggled { page: PAGE_MAIN, row: MAIN_AUTO_FILL_CLIP, on } => {
                self.state.borrow_mut().auto_fill_clip = on;
                if on && self.state.borrow().infinite_ammo {
                    let _ = refill_owned_weapons(g, true);
                }
                say(g, &format!("Auto-Fill Clip: {}", if on { "ON" } else { "OFF" }))?;
            }
            Event::Selected { page: PAGE_LOADOUTS, row } => {
                let id = if row < BuiltinPreset::ALL.len() {
                    Some(LoadoutId::Builtin(BuiltinPreset::ALL[row]))
                } else {
                    let slot = row - BuiltinPreset::ALL.len();
                    (slot < CUSTOM_SLOTS).then_some(LoadoutId::Custom(slot))
                };
                if let Some(id) = id {
                    apply_loadout(g, &self.state, id)?;
                    let updated = self.loadouts_page(g);
                    if let Some(p) = menu.page_mut() {
                        p.set_rows(updated.rows);
                    }
                }
            }
            Event::Selected { page: PAGE_SAVE_CUSTOM, row } => {
                if row < CUSTOM_SLOTS {
                    save_custom_slot(g, row)?;
                    let updated = self.save_custom_page(g);
                    if let Some(p) = menu.page_mut() {
                        p.set_rows(updated.rows);
                    }
                }
            }
            Event::Search { page: PAGE_BROWSE, text } => {
                let rows = self.list_weapons(&text);
                if let Some(p) = menu.page_mut() {
                    p.set_rows(rows);
                }
            }
            Event::Selected { page: PAGE_BROWSE, row } => {
                if let Some(&w) = self.listed_weapons.get(row) {
                    let me = g.player()?;
                    let fallback = self.state.borrow().default_ammo;
                    let rounds = me.max_ammo(w).unwrap_or(fallback).max(1);
                    me.give_weapon(w, rounds)?;
                    let name = menu
                        .page()
                        .and_then(|p| p.rows.get(row))
                        .map(|r| r.label.clone())
                        .unwrap_or_default();
                    say(g, &format!("Equipped {name} ({rounds} rounds)"))?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
