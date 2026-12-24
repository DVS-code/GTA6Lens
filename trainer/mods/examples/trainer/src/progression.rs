use alloc::vec;
use zrox::menu::{Page, Row};
use zrox::{Error, Flow, Game, Result};
use zrox::__private::rt::{engine, layout::game as sites, link, sys};

pub const PAGE: u32 = 381;
const REVEALED: &str = "progression.reveal_map";

pub fn page(g: &Game<'_>) -> Page {
    Page::new(PAGE, "Player Progression", vec![
        Row::action("Unlock All").detail(if crate::cosmetic_unlocks::active() { "Applying" } else { "" })
            .description("Unlocks player and vehicle cosmetics and weapon attachments through the story award system."),
        Row::action("Unlock Map").detail(if g.store().get_bool(REVEALED).unwrap_or(false) { "Saved In VITrainer" } else { "" })
            .description("Reveals the pause map and minimap automatically in future VITrainer sessions."),
    ])
}

pub fn load(g: &Game<'_>) {
    g.every(1_000, |g| {
        if g.store().get_bool(REVEALED).unwrap_or(false) {
            reveal();
        }
        Ok(Flow::Continue)
    });
}

pub fn unlock_map(g: &Game<'_>) -> Result<()> {
    if !reveal() {
        return Err(Error::Refused("the map is still loading"));
    }
    g.store().set(REVEALED, true)?;
    g.store().save()
}

fn readable(address: usize, bytes: usize) -> bool {
    engine::plausible(address) && sys::query(address).is_some_and(|region| {
        region.readable() && address.saturating_add(bytes) <= region.base.saturating_add(region.size)
    })
}

fn set_flag(address: usize) {
    if sys::query(address).is_some_and(|region| region.writable()) {
        // SAFETY: The engine object and field bounds are checked by the caller.
        unsafe {
            if engine::rd::<u8>(address) == 0 {
                engine::wr::<u8>(address, 1);
            }
        }
    }
}

fn reveal() -> bool {
    let getter: extern "C" fn() -> usize =
        unsafe { core::mem::transmute(link::game_addr(sites::MAP_FOG_MANAGER.rva)) };
    let manager = getter();
    if !readable(manager, 0x130) {
        return false;
    }
    // SAFETY: These are the renderer flags and layer table of the pinned manager layout.
    unsafe {
        let buckets = engine::rd::<usize>(manager + 0x120);
        let count = engine::rd::<u32>(manager + 0x128) as usize;
        if count == 0 || count > 256 || !readable(buckets, count * 8) {
            return false;
        }
        set_flag(manager + 0xf1);
        set_flag(manager + 0x110);
        for index in 0..count {
            let mut node = engine::rd::<usize>(buckets + index * 8);
            for _ in 0..32 {
                if !readable(node, 0x18) {
                    break;
                }
                let layer = engine::rd::<usize>(node + 8);
                if readable(layer, 0xde) {
                    set_flag(layer + 0xdd);
                }
                node = engine::rd::<usize>(node + 0x10);
            }
        }
    }
    true
}
