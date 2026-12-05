//! The `mods` folder: every `*.dll` in `<game folder>/mods` is linked into the patched executable.
//!
//! Installing a mod is putting its DLL there (by hand, or with the [store](crate::store)); removing
//! it is deleting it. A mod's settings can sit next to it as `<name>.toml`, embedded with it the way
//! `--config` embeds them for a single mod. Mods are linked in file-name order (case-insensitive),
//! which is also the order they see each hook call in.

use std::path::{Path, PathBuf};

use zrox_rt::config::Config;

use crate::{config_text, easy, ModInput};

/// The folder, relative to the game folder.
pub const MODS_DIR: &str = "mods";

/// A mod found in the folder.
#[derive(Debug, Clone)]
pub struct ModFile {
    pub path: PathBuf,
    /// The file name without `.dll`.
    pub name: String,
    pub dll: Vec<u8>,
    /// The settings to embed: `<name>.toml` next to it, or the built-in settings when the DLL is
    /// the built-in mod and has no file of its own. Checked and normalized.
    pub config: String,
}

impl ModFile {
    pub fn input(&self) -> ModInput<'_> {
        ModInput {
            name: self.name.clone(),
            dll: &self.dll,
            config: self.config.clone(),
        }
    }
}

/// `<game folder>/mods`.
pub fn dir(game_dir: &Path) -> PathBuf {
    game_dir.join(MODS_DIR)
}

/// Every mod in `<game_dir>/mods`, in link order. No folder means no mods.
pub fn scan(game_dir: &Path) -> Result<Vec<ModFile>, String> {
    scan_files(game_dir)?.into_iter().map(|p| load(&p)).collect()
}

/// The paths of the mod DLLs in `<game_dir>/mods`, in link order (not in subfolders).
pub fn scan_files(game_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let d = dir(game_dir);
    let rd = match std::fs::read_dir(&d) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("cannot list {}: {e}", d.display())),
    };
    let mut paths: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")))
        .filter(|p| !p.file_name().unwrap_or_default().to_string_lossy().starts_with('.'))
        .collect();
    paths.sort_by_key(|p| p.file_name().unwrap_or_default().to_string_lossy().to_lowercase());
    Ok(paths)
}

fn load(path: &Path) -> Result<ModFile, String> {
    let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let dll = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let sidecar = path.with_extension("toml");
    let cfg = match std::fs::read(&sidecar) {
        Ok(bytes) => {
            let text = String::from_utf8(bytes).map_err(|_| format!("{} is not UTF-8", sidecar.display()))?;
            let mut c = Config::default();
            easy::merge_config(&mut c, &text, &sidecar.display().to_string())?;
            c
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if easy::default_mod() == Some(dll.as_slice()) {
                easy::default_config()?
            } else {
                Config::default()
            }
        }
        Err(e) => return Err(format!("cannot read {}: {e}", sidecar.display())),
    };
    let config = config_text(&cfg).map_err(|e| format!("{}: {e}", sidecar.display()))?;
    Ok(ModFile {
        path: path.to_path_buf(),
        name,
        dll,
        config,
    })
}

/// File name the built-in mod gets in the mods folder.
pub const BUILT_IN_FILE: &str = "zrox_trainer.dll";
const BUILT_IN_UI_FILE: &str = "zrox_trainer.ui.html";

/// File name the built-in K&M mod gets in the mods folder.
pub const BUILT_IN_KBM_FILE: &str = "zrox_kbm.dll";
const BUILT_IN_KBM_UI_FILE: &str = "zrox_kbm.ui.html";

/// Where the SHA-256 of the built-in mod copies Z-ROX last put in the folder are kept.
const BUILT_IN_STATE: &str = ".built-in.sha256";
const BUILT_IN_KBM_STATE: &str = ".built-in-kbm.sha256";

/// SHA-256 of the trainers built into released versions of zrox.exe (0.1.0 to 0.1.3). Versions
/// before 0.1.2 put the trainer in the folder without recording it in [`BUILT_IN_STATE`]; a copy
/// matching one of these is still Z-ROX's own, untouched, and is updated.
const SHIPPED_BUILT_INS: &[&str] = &[
    "c0c1bf93bd83858118392295b3a13152da94622e1b6706f1c96e0bbe5759ac6e", // 0.1.0
    "27f4269ffbc5ee17a7df6bfd20a98d41c9b9dd64718a04fa6ae924d732bb7945", // 0.1.1
    "085452f1d4b3a56b6b2718961e02520d32dcf380312413b70cc58341a9b8a39b", // 0.1.2
    "c9c8e6a12d30fc265e08cf78e1672bb2a3513b027bc41eb0cc3aafd6fce286ea", // 0.1.3
    "650b495e4c38edadceee2767d529505efdf77b6ba817f7015ccece103ac4a512", // 0.2.0 (Marketplace Default Mod)
];

/// Keeps `mods/zrox_trainer.dll` and `mods/zrox_kbm.dll` (with their `.ui.html` files) up to
/// date with the copies built into this program: creates them on first start, and after an update
/// replaces untouched copies Z-ROX put there earlier (a copy the player replaced or deleted is left
/// alone). Returns whether any file was written.
pub fn seed(game_dir: &Path) -> Result<bool, String> {
    let mut wrote = seed_trainer(game_dir)?;
    if seed_kbm(game_dir)? {
        wrote = true;
    }
    Ok(wrote)
}

fn seed_trainer(game_dir: &Path) -> Result<bool, String> {
    use crate::signed::sha256_hex;
    let Some(dll) = easy::default_mod() else { return Ok(false) };
    let d = dir(game_dir);
    let file = d.join(BUILT_IN_FILE);
    let ui_file = d.join(BUILT_IN_UI_FILE);
    let state = d.join(BUILT_IN_STATE);
    let now = sha256_hex(dll);
    let write = || -> Result<bool, String> {
        std::fs::create_dir_all(&d).map_err(|e| format!("cannot create {}: {e}", d.display()))?;
        crate::fetch::write_atomic(&file, dll)?;
        if let Some(ui) = easy::default_trainer_ui() {
            let _ = crate::fetch::write_atomic(&ui_file, ui.as_bytes());
        }
        crate::fetch::write_atomic(&state, now.as_bytes())?;
        Ok(true)
    };
    if !d.exists() {
        return write();
    }
    let Ok(have) = std::fs::read(&file) else { return Ok(false) }; // deleted by the player
    let have = sha256_hex(&have);
    if have == now {
        if let Some(ui) = easy::default_trainer_ui() {
            if !ui_file.is_file() {
                let _ = crate::fetch::write_atomic(&ui_file, ui.as_bytes());
            }
        }
        if std::fs::read_to_string(&state).map_or(true, |s| s.trim() != now) {
            crate::fetch::write_atomic(&state, now.as_bytes())?;
        }
        return Ok(false);
    }
    let ours = std::fs::read_to_string(&state).is_ok_and(|s| s.trim() == have) || SHIPPED_BUILT_INS.contains(&have.as_str());
    if ours {
        return write();
    }
    Ok(false) // the player's own trainer build
}

fn seed_kbm(game_dir: &Path) -> Result<bool, String> {
    use crate::signed::sha256_hex;
    let Some(dll) = easy::default_kbm_mod() else { return Ok(false) };
    let d = dir(game_dir);
    let file = d.join(BUILT_IN_KBM_FILE);
    let ui_file = d.join(BUILT_IN_KBM_UI_FILE);
    let state = d.join(BUILT_IN_KBM_STATE);
    let now = sha256_hex(dll);
    let write = || -> Result<bool, String> {
        std::fs::create_dir_all(&d).map_err(|e| format!("cannot create {}: {e}", d.display()))?;
        crate::fetch::write_atomic(&file, dll)?;
        if let Some(ui) = easy::default_kbm_ui() {
            let _ = crate::fetch::write_atomic(&ui_file, ui.as_bytes());
        }
        crate::fetch::write_atomic(&state, now.as_bytes())?;
        Ok(true)
    };
    let seeded_before = state.is_file();
    if !seeded_before && !file.exists() {
        // First time this Z-ROX version seeds the K&M mod (including upgrades from older versions).
        return write();
    }
    let Ok(have) = std::fs::read(&file) else { return Ok(false) }; // deleted by the player
    let have = sha256_hex(&have);
    if have == now {
        if let Some(ui) = easy::default_kbm_ui() {
            if std::fs::read_to_string(&ui_file).ok().as_deref() != Some(ui) {
                let _ = crate::fetch::write_atomic(&ui_file, ui.as_bytes());
            }
        }
        if std::fs::read_to_string(&state).map_or(true, |s| s.trim() != now) {
            crate::fetch::write_atomic(&state, now.as_bytes())?;
        }
        return Ok(false);
    }
    let ours = std::fs::read_to_string(&state).is_ok_and(|s| s.trim() == have);
    if ours {
        return write();
    }
    Ok(false) // the player's own K&M build
}

/// What to link for the game in `game_dir`: the mods folder (created with the built-in mod in it
/// when missing, see [`seed`]), or, when it holds no mod, the mod built into this patcher with its
/// settings.
pub fn to_link(game_dir: &Path) -> Result<Vec<ModFile>, String> {
    seed(game_dir)?;
    let hot = hot_files(game_dir);
    let found = scan(game_dir)?;
    if !found.is_empty() {
        return with_hot_reload(found, hot.as_deref(), easy::hot_loader());
    }
    let dll = easy::default_mod().ok_or_else(|| {
        format!(
            "no mod to link: put a mod DLL in {} (this build carries none of its own)",
            dir(game_dir).display()
        )
    })?;
    let built_in = vec![ModFile {
        path: PathBuf::from("(built in)"),
        name: BUILT_IN_FILE.trim_end_matches(".dll").into(),
        dll: dll.to_vec(),
        config: config_text(&easy::default_config()?).map_err(|e| e.to_string())?,
    }];
    with_hot_reload(built_in, hot.as_deref(), easy::hot_loader())
}

/// File name of the hot-reload host (`mods/hotload`, built into this patcher).
pub const HOT_LOADER_FILE: &str = "zrox_hotload.dll";

/// `<game folder>/hotreload`: the mods in it are loaded while the game runs, and reloaded when
/// they change (`zrox::hot`, `docs/hot-reload.md`). Hot reload is on while the folder exists.
pub fn hot_dir(game_dir: &Path) -> PathBuf {
    game_dir.join(zrox_layout::HOT_DIR)
}

/// The file names of the mod DLLs in [`hot_dir`], or `None` when there is no such folder (hot
/// reload off).
pub fn hot_files(game_dir: &Path) -> Option<Vec<String>> {
    let rd = std::fs::read_dir(hot_dir(game_dir)).ok()?;
    let mut names: Vec<String> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| zrox_rt::hot::is_mod_file(n))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    Some(names)
}

/// What to link with hot reload on (`hot`: the DLL names in the hot reload folder; `None` is off):
/// `mods` without the mods that are in the hot reload folder too (the host runs those, and a mod
/// must not run twice), plus the host `loader`, unless the mods folder has its own copy of it.
/// Without a host to link, `mods` stay as they are.
pub fn with_hot_reload(mut mods: Vec<ModFile>, hot: Option<&[String]>, loader: Option<&[u8]>) -> Result<Vec<ModFile>, String> {
    let Some(hot) = hot else { return Ok(mods) };
    let host_stem = HOT_LOADER_FILE.trim_end_matches(".dll");
    let has_host = mods.iter().any(|m| m.name.eq_ignore_ascii_case(host_stem));
    if !has_host && loader.is_none() {
        return Ok(mods);
    }
    mods.retain(|m| m.name.eq_ignore_ascii_case(host_stem) || !hot.iter().any(|h| h.eq_ignore_ascii_case(&format!("{}.dll", m.name))));
    if let (false, Some(dll)) = (has_host, loader) {
        mods.push(ModFile {
            path: PathBuf::from("(built in)"),
            name: host_stem.into(),
            dll: dll.to_vec(),
            config: config_text(&Config::default()).map_err(|e| e.to_string())?,
        });
    }
    Ok(mods)
}

#[cfg(test)]
mod tests {

    #[test]
    fn shipped_built_ins_are_sha256_hex() {
        for h in super::SHIPPED_BUILT_INS {
            assert_eq!(h.len(), 64, "{h}");
            assert!(h.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()), "{h}");
        }
    }

    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("zrox-mods-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join(MODS_DIR)).unwrap();
        d
    }

    #[test]
    fn scans_dlls_in_name_order_with_settings() {
        let d = tmp("scan");
        let m = dir(&d);
        std::fs::write(m.join("b_mod.DLL"), b"b").unwrap();
        std::fs::write(m.join("A_mod.dll"), b"a").unwrap();
        std::fs::write(m.join("A_mod.toml"), "[keys]\nhello = \"F10\"\n").unwrap();
        std::fs::write(m.join("notes.txt"), b"x").unwrap();
        std::fs::write(m.join(".hidden.dll"), b"x").unwrap();
        let found = scan(&d).unwrap();
        let names: Vec<_> = found.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["A_mod", "b_mod"]);
        assert!(found[0].config.contains("hello"));
        assert_eq!(found[1].dll, b"b");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn bad_settings_are_reported() {
        let d = tmp("bad");
        std::fs::write(dir(&d).join("x.dll"), b"x").unwrap();
        std::fs::write(dir(&d).join("x.toml"), "[keys]\nhello = \"NotAKey\"\n").unwrap();
        assert!(scan(&d).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_built_in_copy_follows_updates_unless_changed() {
        let Some(dll) = easy::default_mod() else { return };
        let d = std::env::temp_dir().join(format!("zrox-mods-test-seed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let file = dir(&d).join(BUILT_IN_FILE);
        assert!(seed(&d).unwrap(), "first start creates it");
        assert_eq!(std::fs::read(&file).unwrap(), dll);
        assert!(!seed(&d).unwrap(), "nothing to do");
        // An older built-in copy, recorded as ours: replaced.
        std::fs::write(&file, b"older trainer").unwrap();
        std::fs::write(dir(&d).join(BUILT_IN_STATE), crate::signed::sha256_hex(b"older trainer")).unwrap();
        assert!(seed(&d).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), dll);
        // The player's own build: kept.
        std::fs::write(&file, b"my trainer").unwrap();
        assert!(!seed(&d).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), b"my trainer");
        // Deleted: stays deleted.
        std::fs::remove_file(&file).unwrap();
        assert!(!seed(&d).unwrap());
        assert!(!file.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn file(name: &str) -> ModFile {
        ModFile { path: PathBuf::from(format!("{name}.dll")), name: name.into(), dll: name.as_bytes().to_vec(), config: String::new() }
    }

    fn names(mods: &[ModFile]) -> Vec<&str> {
        mods.iter().map(|m| m.name.as_str()).collect()
    }

    #[test]
    fn hot_reload_links_the_host_and_leaves_out_what_it_loads() {
        let mods = vec![file("zrox_trainer"), file("my_mod")];
        let off = with_hot_reload(mods.clone(), None, Some(b"host")).unwrap();
        assert_eq!(names(&off), ["zrox_trainer", "my_mod"], "no hotreload folder: nothing changes");

        let hot = ["My_Mod.dll".to_string()];
        let on = with_hot_reload(mods.clone(), Some(&hot), Some(b"host")).unwrap();
        assert_eq!(names(&on), ["zrox_trainer", "zrox_hotload"], "my_mod runs from the hot folder only");
        assert_eq!(on[1].dll, b"host");

        let empty = with_hot_reload(mods.clone(), Some(&[]), Some(b"host")).unwrap();
        assert_eq!(names(&empty), ["zrox_trainer", "my_mod", "zrox_hotload"], "an empty folder still gets the host");

        // The player's own host in the mods folder is used instead of the built-in one.
        let own = vec![file("my_mod"), file("zrox_hotload")];
        let r = with_hot_reload(own, Some(&hot), Some(b"host")).unwrap();
        assert_eq!(names(&r), ["zrox_hotload"]);
        assert_eq!(r[0].dll, b"zrox_hotload");

        // No host at all: nothing would load the hot folder, so nothing is left out.
        let none = with_hot_reload(mods, Some(&hot), None).unwrap();
        assert_eq!(names(&none), ["zrox_trainer", "my_mod"]);
    }

    #[test]
    fn hot_files_lists_mod_dlls_only() {
        let d = tmp("hot");
        assert_eq!(hot_files(&d), None, "no folder: off");
        let h = hot_dir(&d);
        std::fs::create_dir_all(&h).unwrap();
        assert_eq!(hot_files(&d), Some(vec![]));
        std::fs::write(h.join("b.dll"), b"b").unwrap();
        std::fs::write(h.join("A.DLL"), b"a").unwrap();
        std::fs::write(h.join("a.toml"), b"").unwrap();
        std::fs::write(h.join(format!("{}a_1_2.dll", zrox_rt::hot::COPY_PREFIX)), b"copy").unwrap();
        assert_eq!(hot_files(&d), Some(vec!["A.DLL".to_string(), "b.dll".to_string()]));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn no_folder_is_no_mods() {
        let d = std::env::temp_dir().join("zrox-mods-test-none-at-all");
        assert!(scan(&d).unwrap().is_empty());
    }
}
