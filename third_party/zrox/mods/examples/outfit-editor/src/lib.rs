//! Outfit editor: an example Z-ROX mod for clothes, sounds and the radio.
//!
//! **F2** opens the wardrobe:
//!
//! * *Clothes*: every item the player wears (the game names them by hash). Selecting one takes it
//!   off; *Put everything back* dresses the player in what they wore when the page opened.
//! * *Save this outfit* / *Wear saved outfit*: keep what the player wears and put it back later.
//! * *Radio*: the stations the radio wheel offers; selecting one hides it from the wheel or brings
//!   it back.
//!
//! Each change plays the game's own menu sound.
//!
//! It shows:
//! * [`zrox::appearance`]: [`Outfit::of`] reads a ped's clothes, [`Outfit::remove`] edits them,
//!   [`Outfit::apply`] dresses the ped (the game streams the clothes in first);
//! * [`zrox::audio`]: the game's menu sounds and the radio station list.

#![no_std]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use zrox::appearance::{Item, Outfit};
use zrox::audio::{self, RadioStation};
use zrox::menu::{Event, Menu, MenuHandler, Page, Row};
use zrox::{Game, Key, Mod, Result};

zrox::register!(register);

fn register(m: &mut Mod) {
    m.menu(Key::F2, Wardrobe::default());
}

/// The game's HUD sound set and two of its sounds (hashes from the game's code).
const MENU_SOUNDS: u32 = 0xC39B_8368;
const SOUND_OK: u32 = 0x2290_93E8;
const SOUND_NO: u32 = 0x9437_2832;

const MAIN: u32 = 0;
const CLOTHES: u32 = 1;
const RADIO: u32 = 2;

const MAIN_CLOTHES: usize = 0;
const MAIN_SAVE: usize = 1;
const MAIN_WEAR: usize = 2;
const MAIN_RADIO: usize = 3;

#[derive(Default)]
struct Wardrobe {
    /// What the player wore when the clothes page opened (to put everything back).
    before: Option<Outfit>,
    /// The items listed on the clothes page.
    items: Vec<Item>,
    /// Kept by *Save this outfit*.
    saved: Option<Outfit>,
    stations: Vec<RadioStation>,
    /// The stations this mod hid (so the page can bring them back).
    hidden: Vec<RadioStation>,
}

fn say(g: &Game<'_>, msg: &str) {
    zrox::log!("{msg}");
    let _ = g.notify(msg);
}

impl Wardrobe {
    fn beep(&mut self, g: &Game<'_>, ok: bool) {
        let _ = audio::play_frontend(g, MENU_SOUNDS, if ok { SOUND_OK } else { SOUND_NO });
    }

    fn clothes_page(&mut self, g: &Game<'_>) -> Result<Page> {
        let me = g.player()?;
        if let Some(o) = self.before.take() {
            o.release(g);
        }
        let now = Outfit::of(g, &me)?;
        self.items = now.items(g);
        self.before = Some(now);
        let mut rows: Vec<Row> = self
            .items
            .iter()
            .map(|i| {
                Row::action(format!("Item {:08X}", i.hash))
                    .detail(format!("style {:08X}", i.variant))
                    .description("Take it off.")
            })
            .collect();
        rows.push(Row::action("Put everything back").description("Dress as when this page opened."));
        Ok(Page::new(CLOTHES, "Clothes", rows))
    }

    /// Dresses the player in `outfit`, then releases it if `release` (the game streams the clothes
    /// in and changes the player first, so this finishes a moment later).
    fn wear(&mut self, g: &Game<'_>, outfit: Outfit, release: bool, what: String) -> Result<()> {
        let me = g.player()?;
        let r = outfit.apply(g, &me, move |g, r| {
            match r {
                Ok(()) => say(g, &what),
                Err(e) => say(g, &format!("Couldn't dress: {e}")),
            }
            if release {
                outfit.release(g);
            }
            Ok(())
        });
        self.beep(g, r.is_ok());
        r
    }

    fn take_off(&mut self, g: &Game<'_>, item: Item) -> Result<()> {
        let me = g.player()?;
        let edited = Outfit::of(g, &me)?;
        if let Err(e) = edited.remove(g, item.hash) {
            edited.release(g);
            self.beep(g, false);
            return Err(e);
        }
        self.wear(g, edited, true, format!("Took off item {:08X}", item.hash))
    }

    fn radio_page(&mut self, g: &Game<'_>) -> Page {
        self.stations = audio::radio_stations(g);
        for h in &self.hidden {
            if !self.stations.contains(h) {
                self.stations.push(*h);
            }
        }
        let current = audio::player_radio_station(g);
        let rows = self
            .stations
            .iter()
            .map(|s| {
                let hidden = self.hidden.contains(s);
                Row::toggle(format!("Station {:08X}", s.hash()), !hidden)
                    .detail(if current == Some(*s) { "playing" } else { "" })
                    .description("On the radio wheel.")
            })
            .collect();
        Page::new(RADIO, "Radio", rows)
    }
}

impl MenuHandler for Wardrobe {
    fn open(&mut self, _: &Game<'_>) -> Result<Page> {
        Ok(Page::new(
            MAIN,
            "Wardrobe",
            alloc::vec![
                Row::submenu("Clothes").description("What you wear; pick an item to take it off."),
                Row::action("Save this outfit").description("Keep what you wear now."),
                Row::action("Wear saved outfit").description("Put the saved outfit back on."),
                Row::submenu("Radio").description("Hide stations from the radio wheel."),
            ],
        ))
    }

    fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()> {
        match event {
            Event::Selected { page: MAIN, row: MAIN_CLOTHES } => menu.push(self.clothes_page(g)?),
            Event::Selected { page: MAIN, row: MAIN_SAVE } => {
                let me = g.player()?;
                let o = Outfit::of(g, &me)?;
                if let Some(old) = self.saved.replace(o) {
                    old.release(g);
                }
                self.beep(g, true);
                say(g, &format!("Saved an outfit of {} items", o.items(g).len()));
            }
            Event::Selected { page: MAIN, row: MAIN_WEAR } => match self.saved {
                Some(o) => self.wear(g, o, false, String::from("Wearing the saved outfit"))?,
                None => {
                    self.beep(g, false);
                    say(g, "No outfit saved yet");
                }
            },
            Event::Selected { page: MAIN, row: MAIN_RADIO } => {
                let page = self.radio_page(g);
                menu.push(page);
            }
            Event::Selected { page: CLOTHES, row } => {
                if let Some(&item) = self.items.get(row) {
                    self.take_off(g, item)?;
                } else if let Some(o) = self.before {
                    // Keep `before`: the page can put everything back again.
                    self.wear(g, o, false, String::from("Put everything back"))?;
                }
            }
            Event::Toggled { page: RADIO, row, on } => {
                if let Some(&s) = self.stations.get(row) {
                    s.set_locked(g, !on);
                    if on {
                        self.hidden.retain(|h| *h != s);
                    } else if !self.hidden.contains(&s) {
                        self.hidden.push(s);
                    }
                    self.beep(g, true);
                }
            }
            _ => {}
        }
        Ok(())
    }
}
