//! Console: an example Z-ROX mod with an in-game command console.
//!
//! Press F2 to open the console (the game's own menu UI), type a command and press Enter. The rows
//! complete the command name and show its usage; commands from every mod in the game are listed,
//! so other mods only need [`Mod::command`] to be reachable from here. The result shows on screen
//! as help text.
//!
//! | Command            | What it does                                     |
//! |--------------------|--------------------------------------------------|
//! | `pos`              | the player's position and heading                |
//! | `tp x y z`         | teleport (z optional: the ground under x, y)     |
//! | `tpw`              | teleport to the waypoint                         |
//! | `heal`             | full health                                      |
//! | `wanted n`         | set the wanted level (0 clears it)               |
//! | `time h [m]`       | set the game clock                               |
//! | `peds [radius]`    | how many people are within the radius (50 m)    |
//! | `items`            | what the player carries (to the log)             |
//! | `item hash [n]`    | give n (1) of an item, by hash                   |
//! | `armour [n]`       | give n (1) body armour items                     |
//! | `interior`         | the interior the player is in                    |
//! | built in           | `help`, `mods`, `exports`, `emit`, `call`, `profile` |
//!
//! It shows:
//! * [`Mod::console`] and [`Mod::command`];
//! * [`Game::profile`](zrox::Game::profile) scopes (run `profile` to write the table to the log).

#![no_std]

extern crate alloc;

use alloc::format;

use zrox::{Args, Error, Item, Key, Mod, Vec3};

zrox::register!(register);

fn register(m: &mut Mod) {
    m.author("Z-ROX").description("An in-game command console");
    m.console(Key::F2);
    m.command("pos", "the player's position and heading", |g, _| {
        let p = g.player()?;
        let at = p.position()?;
        Ok(Args::new().with(format!("{:.1} {:.1} {:.1}, heading {:.0}", at.x, at.y, at.z, p.heading()?)))
    });
    m.command("tp", "x y [z]: teleport (no z: onto the ground)", |g, a| {
        let (Some(x), Some(y)) = (a.float(0), a.float(1)) else { return Err(Error::InvalidArgument("tp x y [z]")) };
        let p = g.player()?;
        // Without a height, start high: the game puts the player on the ground once it has loaded.
        let z = a.float(2).unwrap_or(1000.0);
        p.teleport(Vec3::new(x as f32, y as f32, z as f32))?;
        Ok(Args::new().with(format!("to {x:.0} {y:.0}")))
    });
    m.command("tpw", "teleport to the waypoint", |g, _| {
        g.player()?.teleport_to_waypoint()?;
        Ok(Args::new())
    });
    m.command("heal", "full health", |g, _| {
        g.player()?.heal()?;
        Ok(Args::new().with("healed"))
    });
    m.command("wanted", "n: set the wanted level (0 clears it)", |g, a| {
        let n = a.int(0).ok_or(Error::InvalidArgument("wanted n"))?;
        let p = g.player()?;
        if n <= 0 {
            p.clear_wanted_level()?;
        } else {
            p.set_wanted_level(n as u32)?;
        }
        Ok(Args::new().with(p.wanted_level()?))
    });
    m.command("time", "h [m]: set the game clock", |g, a| {
        let h = a.int(0).ok_or(Error::InvalidArgument("time h [m]"))?;
        let min = a.int(1).unwrap_or(0);
        if !(0..24).contains(&h) || !(0..60).contains(&min) {
            return Err(Error::InvalidArgument("hour 0-23, minute 0-59"));
        }
        g.set_clock(h as u32, min as u32)?;
        Ok(Args::new().with(format!("{h:02}:{min:02}")))
    });
    m.command("items", "what the player carries (listed in the log)", |g, _| {
        let items = g.player()?.items()?;
        for (item, n) in &items {
            let name = g.item_info(*item).and_then(|i| i.name).unwrap_or_default();
            zrox::log!("item {:#010x} x{n} {name}", item.hash());
        }
        Ok(Args::new().with(format!("{} kinds of item, listed in the log", items.len())))
    });
    m.command("item", "hash [n]: give n (1) of an item", |g, a| {
        let hash = a.int(0).ok_or(Error::InvalidArgument("item hash [n]"))?;
        let n = a.int(1).unwrap_or(1).clamp(1, 1000) as u32;
        g.player()?.give_item(Item::from_hash(hash as u32), n)?;
        Ok(Args::new().with(format!("gave {n}")))
    });
    m.command("armour", "[n]: give n (1) body armour items", |g, a| {
        let n = a.int(0).unwrap_or(1).clamp(1, 100) as u32;
        g.player()?.give_armour(n)?;
        Ok(Args::new().with(format!("{n} in the inventory")))
    });
    m.command("interior", "the interior the player is in", |g, _| {
        Ok(Args::new().with(match g.player()?.entity().interior()? {
            Some(id) => format!("interior {id:#x}"),
            None => "outside".into(),
        }))
    });
    m.command("peds", "[radius]: people within the radius (default 50 m)", |g, a| {
        let r = a.float(0).unwrap_or(50.0) as f32;
        let n = g.time("console.peds", || g.nearby_peds(r).map(|v| v.len()))?;
        Ok(Args::new().with(format!("{n} within {r:.0} m")))
    });
}
