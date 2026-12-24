//! What a mod registers: named actions with default hotkeys.

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use zrox_rt::config::{self, Config, SECTION_KEYS, SECTION_MOD};
use zrox_rt::keys::{parse_binding, Chord, Hotkeys};

use crate::menu::MenuHandler;
use crate::{Game, Result};

pub(crate) type ActionFn = Box<dyn FnMut(&Game<'_>) -> Result<()>>;

pub(crate) struct Action {
    pub(crate) name: String,
    pub(crate) default: Option<Chord>,
    pub(crate) run: ActionFn,
}

/// What a mod says about itself: shown in the log when it starts, readable with
/// [`Game::mod_info`](crate::Game::mod_info). Name and version come from the mod's `Cargo.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModInfo {
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    /// Where players get help or updates.
    pub url: String,
}

pub(crate) type StartFn = Box<dyn FnMut(&Game<'_>) -> Result<()>>;

/// The registration handle `register!` passes to the mod.
pub struct Mod {
    pub(crate) info: ModInfo,
    /// Run once, when the player is first in the game.
    pub(crate) on_start: Vec<StartFn>,
    /// Run when this copy of the mod is stopped for a rebuilt one (hot reload).
    pub(crate) on_unload: Vec<StartFn>,
    pub(crate) actions: Vec<Action>,
    /// The mod's menu: the index of its open/close action, and the handler.
    pub(crate) menu: Option<(usize, Box<dyn MenuHandler>)>,
    config: Config,
    /// The actions the player bound in their own config file or saved settings (the embedded
    /// defaults aren't theirs): those keys are used as they are, under larp too.
    pub(crate) player_keys: Vec<String>,
    pub(crate) problems: Vec<String>,
    pub(crate) handlers: crate::events::Handlers,
    pub(crate) exports: Vec<crate::events::Export>,
    pub(crate) zones: Vec<(String, crate::events::Zone)>,
}

impl Mod {
    pub(crate) fn new(config: Config) -> Self {
        Self {
            info: ModInfo::default(),
            on_start: Vec::new(),
            on_unload: Vec::new(),
            actions: Vec::new(),
            menu: None,
            config,
            player_keys: Vec::new(),
            problems: Vec::new(),
            handlers: Default::default(),
            exports: Vec::new(),
            zones: Vec::new(),
        }
    }

    /// Registers an action, run inside the hook when its hotkey is pressed.
    ///
    /// `name` identifies the action in the log and in the config file, where `[keys] name = "..."`
    /// rebinds it (or `"none"` unbinds it). Use lower-case letters, digits and `_`. `key` is the
    /// default binding: a [`Key`](crate::Key) or a [`Chord`] such as `Chord::new(Key::F5).ctrl()`.
    ///
    /// An action returning an error has it logged; [`Error::ModelStreaming`](crate::Error) makes
    /// Z-ROX run the action again shortly.
    pub fn action<F>(&mut self, name: &str, key: impl Into<Chord>, run: F) -> &mut Self
    where
        F: FnMut(&Game<'_>) -> Result<()> + 'static,
    {
        self.add(name, Some(key.into()), Box::new(run))
    }

    /// Registers the mod's menu, opened and closed with `key` (rebindable as `[keys] menu = "..."`).
    /// While it is open, the player's key presses go to the menu (arrows or numpad to move, Enter
    /// to select, Backspace or Escape to go back, letters and digits to search) and no hotkey
    /// action runs. One menu per mod.
    pub fn menu(&mut self, key: impl Into<Chord>, handler: impl MenuHandler + 'static) -> &mut Self {
        if self.menu.is_some() {
            self.problems.push("a second menu was registered; keeping the first".to_string());
            return self;
        }
        let before = self.actions.len();
        self.add("menu", Some(key.into()), Box::new(|_| Ok(())));
        if self.actions.len() > before {
            self.menu = Some((before, Box::new(handler)));
        }
        self
    }

    /// Registers an action with no default hotkey; bind it in the config file.
    pub fn unbound_action<F>(&mut self, name: &str, run: F) -> &mut Self
    where
        F: FnMut(&Game<'_>) -> Result<()> + 'static,
    {
        self.add(name, None, Box::new(run))
    }

    fn add(&mut self, name: &str, default: Option<Chord>, run: ActionFn) -> &mut Self {
        let valid = !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !valid {
            self.problems.push(alloc::format!(
                "action name `{name}` is not lower-case letters, digits and `_`; not registered"
            ));
        } else if self.actions.iter().any(|a| a.name == name) {
            self.problems
                .push(alloc::format!("action `{name}` registered twice; keeping the first"));
        } else {
            self.actions.push(Action {
                name: name.to_string(),
                default,
                run,
            });
        }
        self
    }

    /// The mod's author, for the log and [`ModInfo`].
    pub fn author(&mut self, author: &str) -> &mut Self {
        self.info.author = author.to_string();
        self
    }

    /// A one-line description of the mod.
    pub fn description(&mut self, text: &str) -> &mut Self {
        self.info.description = text.to_string();
        self
    }

    /// Where players get help or updates.
    pub fn url(&mut self, url: &str) -> &mut Self {
        self.info.url = url.to_string();
        self
    }

    /// Runs `f` once, on the first hook call where the player is in the game (after loading). Use
    /// it to set things up or start timers ([`Game::every`](crate::Game::every)). A mod linked into
    /// the game lives as long as the game process; one loaded with hot reload is stopped when a
    /// rebuilt copy replaces it (see [`Mod::on_unload`]), and the new copy runs its start hooks again.
    pub fn on_start<F>(&mut self, f: F) -> &mut Self
    where
        F: FnMut(&Game<'_>) -> Result<()> + 'static,
    {
        self.on_start.push(Box::new(f));
        self
    }

    /// Runs `f` when this copy of the mod is stopped because a rebuilt copy replaces it, or its DLL
    /// was removed from the hot reload folder ([`crate::hot`]). Undo what the game would otherwise
    /// keep from it: delete the peds, vehicles and objects it spawned, remove its blips, restore
    /// settings it changed (time scale, weather, player flags), stop threads it started. Z-ROX
    /// itself closes the mod's menu, hides its images and stops its timers, actions and event
    /// handlers. Hooks run in registration order, on the hook thread; an error is logged. Never run
    /// for a mod linked into the executable (it lives as long as the game).
    pub fn on_unload<F>(&mut self, f: F) -> &mut Self
    where
        F: FnMut(&Game<'_>) -> Result<()> + 'static,
    {
        self.on_unload.push(Box::new(f));
        self
    }

    /// A free-form setting from the config's `[mod]` section.
    pub fn setting(&self, key: &str) -> Option<&str> {
        self.config.get(&alloc::format!("{SECTION_MOD}.{key}"))
    }

    /// A `[mod]` setting as a number (decimal or `0x` hex). A malformed value is logged and ignored.
    pub fn setting_u64(&mut self, key: &str) -> Option<u64> {
        let v = self.setting(key)?;
        match config::parse_u64(v) {
            Some(n) => Some(n),
            None => {
                let v = v.to_string();
                self.problems.push(alloc::format!("`mod.{key}` = {v} is not a number; ignored"));
                None
            }
        }
    }

    /// A `[mod]` setting as a boolean. A malformed value is logged and ignored.
    pub fn setting_bool(&mut self, key: &str) -> Option<bool> {
        let v = self.setting(key)?;
        match config::parse_bool(v) {
            Some(b) => Some(b),
            None => {
                let v = v.to_string();
                self.problems.push(alloc::format!("`mod.{key}` = {v} is not true/false; ignored"));
                None
            }
        }
    }

    /// The hotkeys after config overrides, one binding per action (same order), plus complaints.
    /// With `strict`, a `[keys]` entry naming no action of this mod is one of them (not when other
    /// mods share the config).
    pub(crate) fn bindings(&self, strict: bool) -> (Hotkeys, Vec<String>) {
        let mut hk = Hotkeys::new();
        let mut bad = Vec::new();
        let overrides = self.config.section(SECTION_KEYS);
        // SAFETY: only looks the modules up among those already loaded.
        let host = if unsafe { zrox_rt::win32::find_module("vodka.exe") }.is_some() {
            Some(Host::Vodka)
        } else if unsafe { zrox_rt::win32::find_module("larp.exe") }.is_some() {
            Some(Host::Larp)
        } else {
            None
        };
        let larp = host.is_some();
        let host = host.unwrap_or(Host::Larp);
        for a in &self.actions {
            let theirs = self.player_keys.iter().any(|k| *k == a.name);
            let chord = match overrides.iter().find(|(k, _)| *k == a.name) {
                Some((_, v)) => match parse_binding(v) {
                    // The built-in key list's choice, under larp: off larp's own keys.
                    Ok(c) if larp && !theirs => {
                        let moved = c.map(|c| host.free(c));
                        if let (Some(from), Some(to), true) = (c, moved, moved != c) {
                            bad.push(alloc::format!("`{}`: {from} is {}'s own key, so it's on {to} under {} (set `keys.{}` to choose)",
                                a.name, host.name(), host.name(), a.name));
                        }
                        moved
                    }
                    Ok(c) => c,
                    Err(e) => {
                        bad.push(alloc::format!("`keys.{}` = {v}: {e}; keeping the default", a.name));
                        a.default
                    }
                },
                None if larp => {
                    let moved = a.default.map(|c| host.free(c));
                    if let (Some(from), Some(to), true) = (a.default, moved, moved != a.default) {
                        bad.push(alloc::format!("`{}`: {from} is {}'s own key, so it's on {to} under {} (set `keys.{}` to choose)",
                            a.name, host.name(), host.name(), a.name));
                    }
                    moved
                }
                None => a.default,
            };
            hk.add(chord);
        }
        for (k, _) in overrides.iter().filter(|_| strict) {
            if !self.actions.iter().any(|a| a.name == *k) {
                bad.push(alloc::format!("`keys.{k}`: no action has that name"));
            }
        }
        for (i, j) in hk.conflicts() {
            bad.push(alloc::format!(
                "`{}` and `{}` share a hotkey; both will run",
                self.actions[i].name,
                self.actions[j].name
            ));
        }
        (hk, bad)
    }
}

/// The translation layer running the game, whose own keys the built-in hotkeys move off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Host {
    Larp,
    /// VODKA, larp's fork: larp's keys, and F5 (force on foot) and F8 (vehicle camera centring),
    /// which go to F2 and Home.
    Vodka,
}

impl Host {
    fn name(self) -> &'static str {
        match self {
            Self::Larp => "larp",
            Self::Vodka => "VODKA",
        }
    }

    /// A default key the layer keeps for itself moved to one it leaves free.
    fn free(self, chord: zrox_rt::keys::Chord) -> zrox_rt::keys::Chord {
        use zrox_rt::keys::Key;
        let mut moved = larp_free(chord);
        if self == Self::Vodka {
            match chord.key {
                // With its modifiers kept: Shift+F8, Ctrl+F8 ... stay apart.
                Key::F5 => moved.key = Key::F2,
                Key::F8 => moved.key = Key::Home,
                _ => {}
            }
        }
        moved
    }
}

/// A default key larp keeps for itself (F6 lets the mouse go, F7 its first-person view, F9 its
/// performance panel, F10 its settings) moved to one it leaves free; any other key as it is.
fn larp_free(chord: zrox_rt::keys::Chord) -> zrox_rt::keys::Chord {
    use zrox_rt::keys::Key;
    let mut moved = chord;
    match chord.key {
        Key::F6 => moved.key = Key::F3,
        Key::F7 => moved.key = Key::F1,
        Key::F9 => {
            moved.key = Key::F3;
            moved.shift = true;
        }
        Key::F10 => {
            moved.key = Key::F1;
            moved.shift = true;
        }
        _ => {}
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;
    use zrox_rt::keys::{Key, KeyState};

    #[test]
    fn larp_keys_move_to_free_ones() {
        use zrox_rt::keys::Chord;
        let f6 = Chord::new(Key::F6);
        assert_eq!(larp_free(f6).key, Key::F3);
        let ctrl_f6 = Chord { ctrl: true, ..f6 };
        let moved = larp_free(ctrl_f6);
        assert_eq!((moved.key, moved.ctrl, moved.shift), (Key::F3, true, false));
        let moved = larp_free(Chord::new(Key::F9));
        assert_eq!((moved.key, moved.shift), (Key::F3, true));
        assert_eq!(larp_free(Chord::new(Key::F7)).key, Key::F1);
        assert_eq!(larp_free(Chord::new(Key::F8)), Chord::new(Key::F8));
        assert_eq!(larp_free(Chord::new(Key::F4)), Chord::new(Key::F4));
        // VODKA also keeps F5 and F8; F6 moves as under larp.
        assert_eq!(Host::Vodka.free(Chord::new(Key::F5)).key, Key::F2);
        assert_eq!(Host::Vodka.free(Chord::new(Key::F8)).key, Key::Home);
        let shift_f8 = Host::Vodka.free(Chord { shift: true, ..Chord::new(Key::F8) });
        assert_eq!((shift_f8.key, shift_f8.shift), (Key::Home, true));
        assert_eq!(Host::Vodka.free(f6).key, Key::F3);
        assert_eq!(Host::Larp.free(Chord::new(Key::F5)), Chord::new(Key::F5));
        assert_eq!(Host::Vodka.free(Chord::new(Key::F4)), Chord::new(Key::F4));
    }

    fn with_config(text: &str) -> Mod {
        let (c, p) = Config::parse(text);
        assert!(p.is_empty(), "{p:?}");
        Mod::new(c)
    }

    struct Down(&'static [Key]);
    impl KeyState for Down {
        fn is_down(&self, k: Key) -> bool {
            self.0.contains(&k)
        }
    }

    #[test]
    fn defaults_and_overrides() {
        let mut m = with_config("[keys]\nspawn = \"Ctrl+F5\"\nclear = none\n");
        m.action("spawn", Key::F5, |_| Ok(()))
            .action("give", Key::F6, |_| Ok(()))
            .action("clear", Key::F7, |_| Ok(()));
        m.unbound_action("extra", |_| Ok(()));
        let (mut hk, bad) = m.bindings(true);
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(hk.binding(0), Some(Chord::new(Key::F5).ctrl()));
        assert_eq!(hk.binding(1), Some(Chord::new(Key::F6)));
        assert_eq!(hk.binding(2), None);
        assert_eq!(hk.binding(3), None);
        assert_eq!(hk.poll(&Down(&[Key::F5])), Vec::<usize>::new(), "plain F5 no longer bound");
        assert_eq!(hk.poll(&Down(&[Key::Ctrl, Key::F5, Key::F6])), vec![0]);
    }

    #[test]
    fn bad_overrides_are_reported() {
        let mut m = with_config("keys.spawn = F99\nkeys.nope = F1\nkeys.give = F5\n");
        m.action("spawn", Key::F5, |_| Ok(())).action("give", Key::F6, |_| Ok(()));
        let (hk, bad) = m.bindings(true);
        assert_eq!(hk.binding(0), Some(Key::F5.into()), "default kept");
        assert_eq!(bad.len(), 3, "{bad:?}");
        assert!(bad[0].contains("keys.spawn") && bad[1].contains("keys.nope") && bad[2].contains("share a hotkey"));
    }

    #[test]
    fn other_mods_keys_are_not_complaints() {
        let mut m = with_config("keys.spawn = F99\nkeys.other_mods_action = F1\n");
        m.action("spawn", Key::F5, |_| Ok(()));
        let (_, bad) = m.bindings(false);
        assert_eq!(bad.len(), 1, "only the bad key: {bad:?}");
        assert!(bad[0].contains("keys.spawn"));
    }

    #[test]
    fn names_are_checked() {
        let mut m = with_config("");
        m.action("Spawn Car", Key::F5, |_| Ok(()))
            .action("ok_1", Key::F6, |_| Ok(()))
            .action("ok_1", Key::F7, |_| Ok(()));
        assert_eq!(m.actions.len(), 1);
        assert_eq!(m.problems.len(), 2);
    }

    #[test]
    fn metadata_and_start_hooks() {
        let mut m = with_config("");
        m.author("someone").description("does things").url("https://example.org").on_start(|_| Ok(())).on_unload(|_| Ok(()));
        assert_eq!(m.info.author, "someone");
        assert_eq!(m.info.description, "does things");
        assert_eq!(m.info.url, "https://example.org");
        assert_eq!(m.on_start.len(), 1);
        assert_eq!(m.on_unload.len(), 1);
        assert!(m.problems.is_empty());
    }

    #[test]
    fn mod_settings() {
        let mut m = with_config("[mod]\nvehicle = 0x10\nflag = yes\nbroken = zz\n");
        assert_eq!(m.setting("vehicle"), Some("0x10"));
        assert_eq!(m.setting_u64("vehicle"), Some(16));
        assert_eq!(m.setting_bool("flag"), Some(true));
        assert_eq!(m.setting_u64("broken"), None);
        assert_eq!(m.setting("missing"), None);
        assert_eq!(m.problems.len(), 1);
    }
}
