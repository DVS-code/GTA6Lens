//! Teleports: an example Z-ROX mod that saves teleport locations and keeps them between sessions.
//!
//! Press Home for the menu: "Save this spot" asks for a name and stores where the player stands;
//! every saved spot is a row, selecting one teleports there. The spots live in the mod's store
//! (`mods\zrox-teleports\store.txt` next to the game), so they are there the next time the game
//! runs. A `spots.txt` in the mod's folder (`name x y z` per line) is read on start and its spots
//! added, so spot lists can be shared.
//!
//! With the console mod installed, the same is reachable as commands: `tp_save [name]`,
//! `tp_go name`, `tp_list`, `tp_delete name`.
//!
//! Settings (`mods\zrox-teleports.toml` or the saved `settings.toml`):
//!
//! ```toml
//! [mod]
//! max_spots = 20      # the most spots kept
//! ```
//!
//! The mod writes `last = "<spot>"` back to its settings when it teleports.
//!
//! It shows [`Game::ask_text`](zrox::Game::ask_text), [`Game::store`](zrox::Game::store), [`Game::settings`](zrox::Game::settings) with
//! write-back, [`Game::read_mod_text`](zrox::Game::read_mod_text), a menu, and commands.

#![no_std]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use zrox::menu::{Event, Menu, MenuHandler, Page, Row};
use zrox::{Args, Error, Game, Key, Mod, Result, Vec3};

const PREFIX: &str = "spot.";
const DEFAULT_MAX: u64 = 20;

zrox::register!(register);

fn register(m: &mut Mod) {
    m.author("Z-ROX").description("Saved teleport locations");
    m.menu(Key::Home, Spots);
    m.on_start(|g| {
        let added = import_file(g);
        zrox::log!("teleports: {} saved spot(s){}", spots(g).len(), if added > 0 { format!(", {added} added from spots.txt") } else { String::new() });
        Ok(())
    });
    m.command("tp_save", "[name]: save this spot", |g, a| {
        let name = save_here(g, a.str(0))?;
        Ok(Args::new().with(format!("saved {name}")))
    });
    m.command("tp_go", "name: teleport to a saved spot", |g, a| {
        let name = a.get(0).map(|v| v.to_string()).ok_or(Error::InvalidArgument("tp_go name"))?;
        go(g, &name)?;
        Ok(Args::new().with(format!("at {name}")))
    });
    m.command("tp_list", "the saved spots", |g, _| {
        let names: Vec<String> = spots(g).into_iter().map(|(n, _)| n).collect();
        Ok(Args::new().with(if names.is_empty() { "none".to_string() } else { names.join(", ") }))
    });
    m.command("tp_delete", "name: forget a saved spot", |g, a| {
        let name = a.get(0).map(|v| v.to_string()).ok_or(Error::InvalidArgument("tp_delete name"))?;
        if g.store().remove(&format!("{PREFIX}{name}")) {
            Ok(Args::new().with(format!("deleted {name}")))
        } else {
            Err(Error::NotFound)
        }
    });
    // Other mods can ask how many spots there are.
    m.export("count", "-> the number of saved spots", |g, _| Ok(Args::new().with(spots(g).len())));
}

/// The saved spots, `(name, position)`, in the order saved.
fn spots(g: &Game) -> Vec<(String, Vec3)> {
    g.store()
        .with_prefix(PREFIX)
        .into_iter()
        .filter_map(|(n, v)| Some((n, zrox::storage::parse_vec3(&v)?)))
        .collect()
}

fn save_here(g: &Game, name: Option<&str>) -> Result<String> {
    let at = g.player()?.position()?;
    let max = g.settings().get_u64("max_spots").unwrap_or(DEFAULT_MAX) as usize;
    let have = spots(g);
    if have.len() >= max {
        return Err(Error::Refused("the most spots are saved (raise max_spots)"));
    }
    let name = match name {
        Some(n) => n.to_string(),
        None => (1..).map(|i| format!("spot{i}")).find(|n| !have.iter().any(|(h, _)| h == n)).unwrap_or_default(),
    };
    g.store().set_vec3(&format!("{PREFIX}{name}"), at)?;
    Ok(name)
}

fn go(g: &Game, name: &str) -> Result<()> {
    let at = g.store().get_vec3(&format!("{PREFIX}{name}")).ok_or(Error::NotFound)?;
    g.player()?.teleport(at)?;
    let s = g.settings();
    s.set("last", name)?;
    s.save()
}

/// Adds the spots in `spots.txt` the store doesn't have yet. Returns how many.
fn import_file(g: &Game) -> usize {
    let Ok(text) = g.read_mod_text("spots.txt") else { return 0 };
    let mut added = 0;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let w: Vec<&str> = line.split_whitespace().collect();
        let [name, x, y, z] = w[..] else { continue };
        let (Ok(x), Ok(y), Ok(z)) = (x.parse::<f32>(), y.parse::<f32>(), z.parse::<f32>()) else { continue };
        let key = format!("{PREFIX}{name}");
        if g.store().get(&key).is_none() && g.store().set_vec3(&key, Vec3::new(x, y, z)).is_ok() {
            added += 1;
        }
    }
    added
}

struct Spots;

impl Spots {
    fn page(g: &Game) -> Page {
        let here = g.player().and_then(|p| p.position()).ok();
        let mut rows = alloc::vec![Row::action("Save this spot")];
        for (name, at) in spots(g) {
            let detail = here.map_or(String::new(), |h| format!("{:.0} m", h.distance(at)));
            rows.push(Row::action(name).detail(detail).description(format!("{:.0}, {:.0}, {:.0}", at.x, at.y, at.z)));
        }
        let last = g.settings().get("last").map_or(String::new(), |l| format!(" (last: {l})"));
        Page::new(1, format!("Teleports{last}"), rows)
    }
}

impl MenuHandler for Spots {
    fn open(&mut self, g: &Game<'_>) -> Result<Page> {
        Ok(Self::page(g))
    }

    fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()> {
        let Event::Selected { row, .. } = event else { return Ok(()) };
        if row == 0 {
            // Ask for a name (the menu makes way for the text field), then save.
            menu.close();
            let suggested = (1..).map(|i| format!("spot{i}")).find(|n| !spots(g).iter().any(|(h, _)| h == n)).unwrap_or_default();
            return g.ask_text("Name this spot", &suggested, |g, answer| {
                let Some(name) = answer.map(|a| a.trim().replace(' ', "_")).filter(|a| !a.is_empty()) else { return Ok(()) };
                let name = save_here(g, Some(&name))?;
                g.notify(&format!("Saved {name}"))
            });
        }
        let Some((name, _)) = spots(g).into_iter().nth(row - 1) else { return Err(Error::NotFound) };
        go(g, &name)?;
        menu.close();
        Ok(())
    }
}
