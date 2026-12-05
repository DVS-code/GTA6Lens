//! Example Z-ROX mod: screen filters of its own. The filters are timecycle modifiers, defined in
//! `filters.xml` (the game's own modifier format) and loaded into the game as data, the way the
//! game loads its own files. F3 cycles noir, dusk, clean (no vignette / DoF / grain / CA), off;
//! Shift+F3 reloads `filters.xml` from `mods\filters\` in the game folder, if there is one (edit
//! it while the game runs).

#![no_std]

extern crate alloc;

use core::cell::Cell;

use zrox::{DataFile, DataFileKind, Game, Key, Mod, Result};

static BUILT_IN: &[u8] = include_bytes!("filters.xml");
const FILTERS: [&str; 3] = ["zrox_filters_noir", "zrox_filters_dusk", "zrox_filters_clean"];

struct State {
    next: Cell<usize>,
    file: core::cell::RefCell<Option<DataFile>>,
}
// SAFETY: actions only run on Z-ROX's home thread.
unsafe impl Sync for State {}
static S: State = State { next: Cell::new(0), file: core::cell::RefCell::new(None) };

zrox::register!(|m: &mut Mod| {
    m.description("Screen filters of its own, loaded as game data");
    m.action("filter_next", Key::F3, next);
    m.action("filter_reload", zrox::Chord::new(Key::F3).shift(), reload);
});

/// Loads the filters once: from `mods\filters\filters.xml` if present, else the built-in copy.
fn ensure_loaded(g: &Game) -> Result<()> {
    if S.file.borrow().is_some() {
        return Ok(());
    }
    let path = alloc::format!("{}mods\\filters\\filters.xml", zrox::files::game_folder());
    let data = zrox::files::read_leaked(&path, 1 << 20).unwrap_or(BUILT_IN);
    let f = g.load_data_bytes(DataFileKind::TimecycleModifiers, "filters.xml", data)?;
    *S.file.borrow_mut() = Some(f);
    Ok(())
}

fn next(g: &Game) -> Result<()> {
    ensure_loaded(g)?;
    let i = S.next.get();
    S.next.set((i + 1) % (FILTERS.len() + 1));
    match FILTERS.get(i) {
        Some(name) => g.set_timecycle_modifier(name),
        None => {
            g.clear_timecycle_modifier();
            Ok(())
        }
    }
}

fn reload(g: &Game) -> Result<()> {
    g.clear_timecycle_modifier();
    S.next.set(0);
    if let Some(f) = S.file.borrow_mut().take() {
        g.unload_data_file(f);
    }
    ensure_loaded(g)?;
    zrox::log!("filters reloaded");
    Ok(())
}
