//! The no-options path: the mod and settings built into this patcher, the default output name, and
//! "make sure there is an up-to-date patched copy next to the game" for launchers.

use std::path::{Path, PathBuf};

use zrox_layout::game::SUPPORTED;
use zrox_rt::config::Config;

use crate::{inspect, patch_mods};

/// The mod built into this patcher (the example trainer, when it was built first).
#[cfg(zrox_default_mod)]
pub fn default_mod() -> Option<&'static [u8]> {
    Some(include_bytes!(env!("ZROX_DEFAULT_MOD_PATH")))
}
#[cfg(not(zrox_default_mod))]
pub fn default_mod() -> Option<&'static [u8]> {
    None
}

/// The hot-reload host built into this patcher (`mods/hotload`, when it was built first): linked
/// when the game folder has a `hotreload` folder, see [`crate::mods::to_link`].
#[cfg(zrox_hot_loader)]
pub fn hot_loader() -> Option<&'static [u8]> {
    Some(include_bytes!(env!("ZROX_HOT_LOADER_PATH")))
}
#[cfg(not(zrox_hot_loader))]
pub fn hot_loader() -> Option<&'static [u8]> {
    None
}

#[cfg(zrox_default_config)]
const DEFAULT_CONFIG: Option<&str> = Some(include_str!(env!("ZROX_DEFAULT_CONFIG_PATH")));
#[cfg(not(zrox_default_config))]
const DEFAULT_CONFIG: Option<&str> = None;

/// Custom launcher settings UI for the built-in trainer mod.
#[cfg(zrox_default_trainer_ui)]
pub fn default_trainer_ui() -> Option<&'static str> {
    Some(include_str!(env!("ZROX_DEFAULT_TRAINER_UI_PATH")))
}
#[cfg(not(zrox_default_trainer_ui))]
pub fn default_trainer_ui() -> Option<&'static str> {
    None
}

/// The built-in semantic Keyboard & Mouse mod (`zrox_kbm.dll`), when built first.
#[cfg(zrox_default_kbm)]
pub fn default_kbm_mod() -> Option<&'static [u8]> {
    Some(include_bytes!(env!("ZROX_DEFAULT_KBM_PATH")))
}
#[cfg(not(zrox_default_kbm))]
pub fn default_kbm_mod() -> Option<&'static [u8]> {
    None
}

/// Custom launcher settings UI for the built-in K&M mod (`zrox_kbm.ui.html`).
#[cfg(zrox_default_kbm_ui)]
pub fn default_kbm_ui() -> Option<&'static str> {
    Some(include_str!(env!("ZROX_DEFAULT_KBM_UI_PATH")))
}
#[cfg(not(zrox_default_kbm_ui))]
pub fn default_kbm_ui() -> Option<&'static str> {
    None
}

/// Parses `text` (from `from`, for messages) into `cfg`.
pub fn merge_config(cfg: &mut Config, text: &str, from: &str) -> Result<(), String> {
    let (c, problems) = Config::parse(text);
    if let Some(p0) = problems.first() {
        return Err(format!("{from}: {p0}"));
    }
    cfg.merge(c);
    Ok(())
}

/// The settings that go with the built-in mod (its hotkeys and so on).
pub fn default_config() -> Result<Config, String> {
    let mut c = Config::default();
    if let Some(text) = DEFAULT_CONFIG {
        merge_config(&mut c, text, "built-in settings")?;
    }
    Ok(c)
}

/// `<dir>/<stem>.zrox` next to the game. Not an `.exe`: the copy only runs inside VIctory, and
/// Windows would answer a double-click on an `.exe` with "missing DLL" messages for the console
/// parts VIctory provides.
pub fn default_out(input: &Path) -> PathBuf {
    let stem = input.file_stem().map_or("game".into(), |s| s.to_string_lossy());
    input.with_file_name(format!("{stem}.zrox"))
}

/// Where VITrainer 0.1.0 wrote the copy (`<stem>_zrox.exe`); removed when VITrainer wrote it.
fn old_out(input: &Path) -> PathBuf {
    let stem = input.file_stem().map_or("game".into(), |s| s.to_string_lossy());
    input.with_file_name(format!("{stem}_zrox.exe"))
}

/// Patches `game` with every mod in the `mods` folder next to it (or, when it holds none, the
/// built-in mod and settings; see [`crate::mods::to_link`]) into [`default_out`], unless an
/// identical file is already there, so adding or removing a mod is picked up on the next start.
/// Returns the patched file. Never replaces a file this patcher did not write.
pub fn ensure_patched(game: &Path) -> Result<PathBuf, String> {
    let mods = crate::mods::to_link(game.parent().unwrap_or(Path::new(".")))?;
    let inputs: Vec<_> = mods.iter().map(crate::mods::ModFile::input).collect();
    let exe = std::fs::read(game).map_err(|e| format!("cannot read {}: {e}", game.display()))?;
    let (bytes, _) = patch_mods(&exe, &inputs, &SUPPORTED).map_err(|e| format!("{}: {e}", game.display()))?;
    drop(exe);
    let out = default_out(game);
    let old = old_out(game);
    if std::fs::read(&old).is_ok_and(|b| inspect(&b).is_ok()) {
        let _ = std::fs::remove_file(&old);
    }
    match std::fs::read(&out) {
        Ok(old) if old == bytes => return Ok(out),
        Ok(old) if inspect(&old).is_err() => return Err(format!("{} exists and was not written by VITrainer; move it away", out.display())),
        _ => {}
    }
    // Write beside it, then replace, so a failed write never leaves half a game.
    let tmp = out.with_extension("zrox.tmp");
    std::fs::write(&tmp, &bytes).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &out).map_err(|e| format!("cannot write {}: {e}", out.display()))?;
    Ok(out)
}
