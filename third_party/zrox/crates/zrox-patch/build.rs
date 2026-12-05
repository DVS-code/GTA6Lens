// Embeds the example trainer mod when it has been built (build.sh does that first), so
// `zrox-patch <exe> -o <out>` works without `--mod`. Point ZROX_DEFAULT_MOD at another DLL to
// embed that instead, and ZROX_DEFAULT_CONFIG at the zrox.toml to embed with it. Also embeds the
// hot-reload host (mods/hotload) when it has been built.
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let path = std::env::var("ZROX_DEFAULT_MOD")
        .map(PathBuf::from)
        .unwrap_or_else(|_| manifest.join("../../mods/examples/trainer/target/x86_64-pc-windows-msvc/release/zrox_trainer.dll"));
    println!("cargo::rerun-if-env-changed=ZROX_DEFAULT_MOD");
    println!("cargo::rerun-if-changed={}", path.display());
    println!("cargo::rustc-check-cfg=cfg(zrox_default_mod)");
    if path.exists() {
        println!("cargo::rustc-cfg=zrox_default_mod");
        println!("cargo::rustc-env=ZROX_DEFAULT_MOD_PATH={}", path.canonicalize().unwrap().display());
    }
    // The hot-reload host, linked when the game folder has a `hotreload` folder (build.sh builds it
    // first). ZROX_HOT_LOADER points at another build.
    let hot = std::env::var("ZROX_HOT_LOADER")
        .map(PathBuf::from)
        .unwrap_or_else(|_| manifest.join("../../mods/hotload/target/x86_64-pc-windows-msvc/release/zrox_hotload.dll"));
    println!("cargo::rerun-if-env-changed=ZROX_HOT_LOADER");
    println!("cargo::rerun-if-changed={}", hot.display());
    println!("cargo::rustc-check-cfg=cfg(zrox_hot_loader)");
    if hot.exists() {
        println!("cargo::rustc-cfg=zrox_hot_loader");
        println!("cargo::rustc-env=ZROX_HOT_LOADER_PATH={}", hot.canonicalize().unwrap().display());
    }
    // The settings embedded with the default mod (its hotkeys etc.), so nobody has to set them up.
    let config = std::env::var("ZROX_DEFAULT_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|_| manifest.join("../../mods/examples/trainer/zrox.toml"));
    println!("cargo::rerun-if-env-changed=ZROX_DEFAULT_CONFIG");
    println!("cargo::rerun-if-changed={}", config.display());
    println!("cargo::rustc-check-cfg=cfg(zrox_default_config)");
    if config.exists() {
        println!("cargo::rustc-cfg=zrox_default_config");
        println!("cargo::rustc-env=ZROX_DEFAULT_CONFIG_PATH={}", config.canonicalize().unwrap().display());
    }
    // Optional custom settings UI for the default trainer mod.
    let trainer_ui = manifest.join("../../mods/examples/trainer/zrox_trainer.ui.html");
    println!("cargo::rerun-if-changed={}", trainer_ui.display());
    println!("cargo::rustc-check-cfg=cfg(zrox_default_trainer_ui)");
    if trainer_ui.exists() {
        println!("cargo::rustc-cfg=zrox_default_trainer_ui");
        println!("cargo::rustc-env=ZROX_DEFAULT_TRAINER_UI_PATH={}", trainer_ui.canonicalize().unwrap().display());
    }
    // Built-in semantic K&M mod + settings UI (so native victory.exe gets K&M out of the box).
    let kbm = std::env::var("ZROX_KBM_MOD")
        .map(PathBuf::from)
        .unwrap_or_else(|_| manifest.join("../../mods/examples/kbm/target/x86_64-pc-windows-msvc/release/zrox_kbm.dll"));
    println!("cargo::rerun-if-env-changed=ZROX_KBM_MOD");
    println!("cargo::rerun-if-changed={}", kbm.display());
    println!("cargo::rustc-check-cfg=cfg(zrox_default_kbm)");
    if kbm.exists() {
        println!("cargo::rustc-cfg=zrox_default_kbm");
        println!("cargo::rustc-env=ZROX_DEFAULT_KBM_PATH={}", kbm.canonicalize().unwrap().display());
    }
    let kbm_ui = manifest.join("../../mods/examples/kbm/zrox_kbm.ui.html");
    println!("cargo::rerun-if-changed={}", kbm_ui.display());
    println!("cargo::rustc-check-cfg=cfg(zrox_default_kbm_ui)");
    if kbm_ui.exists() {
        println!("cargo::rustc-cfg=zrox_default_kbm_ui");
        println!("cargo::rustc-env=ZROX_DEFAULT_KBM_UI_PATH={}", kbm_ui.canonicalize().unwrap().display());
    }
}
