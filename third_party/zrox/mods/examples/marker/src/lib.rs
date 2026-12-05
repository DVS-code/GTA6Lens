//! Marker: an example Z-ROX mod that talks to the player through the game's own UI.
//!
//! | Action         | Default | What it does                                                          |
//! |----------------|---------|-----------------------------------------------------------------------|
//! | `mark_vehicle` | Home    | Puts a blip on the nearest vehicle, sets the map waypoint there (the  |
//! |                |         | game draws the route) and says so in the help box.                    |
//! | `mark_here`    | Insert  | Puts a named blip where the player stands, with a subtitle.           |
//! | `clear_marks`  | PageUp  | Removes this mod's blips and the waypoint.                             |
//!
//! Every call here is one-shot: the game keeps the help text and subtitles up for their duration and
//! the blips on the map until they are removed.

#![no_std]

extern crate alloc;

use alloc::format;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;

use zrox::{Blip, BlipType, Error, Key, Mod};

/// How far to look for a vehicle.
const SEARCH_RADIUS_M: f32 = 150.0;

zrox::register!(register);

fn register(m: &mut Mod) {
    let blips: Rc<RefCell<Vec<Blip>>> = Rc::new(RefCell::new(Vec::new()));

    let mine = blips.clone();
    m.action("mark_vehicle", Key::Home, move |g| {
        let car = g.nearest_vehicle(SEARCH_RADIUS_M)?;
        let at = car.position()?;
        // A blip that stays on the vehicle, in the game's ally colour.
        let blip = g.add_blip_on_vehicle(BlipType::CAR, &car)?;
        g.set_blip_style(blip, BlipType::FRIENDLY, true)?;
        g.set_blip_name(blip, "Marked vehicle")?;
        mine.borrow_mut().push(blip);
        g.set_waypoint(at)?;
        let d = g.player()?.position()?.distance(at);
        g.help_text(&format!("Vehicle marked {d:.0} m away. The route is on your map."), 6000)
    });

    let mine = blips.clone();
    m.action("mark_here", Key::Insert, move |g| {
        let kind = BlipType::WAYPOINT;
        let blip = g.add_blip(kind, g.player()?.position()?)?;
        let n = {
            let mut list = mine.borrow_mut();
            list.push(blip);
            list.len()
        };
        g.set_blip_name(blip, &format!("Mark {n}"))?;
        g.subtitle(&format!("Mark {n} placed."), 3000).map(|_| ())
    });

    m.action("clear_marks", Key::PageUp, move |g| {
        let list: Vec<Blip> = blips.borrow_mut().drain(..).collect();
        let n = list.iter().filter(|b| g.remove_blip(**b).is_ok()).count();
        g.clear_waypoint()?;
        if n == 0 {
            return Err(Error::NotFound);
        }
        g.big_message("Marks cleared", &format!("{n} removed"), 3.0)
    });
}
