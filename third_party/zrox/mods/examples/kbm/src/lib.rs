//! Native semantic Keyboard & Mouse input + dynamic K&M button prompt rewriting for GTA VI.
//!
//! Works inside any native `victory.exe` / `kelvaroq-engine.exe` runtime (not only
//! `default_emulator.dll`). If `default_emulator.dll` or an earlier mod has already patched the
//! input/prompt sites, this mod skips silently.
//!
//! Settings (`[mod]` in `mods/zrox_kbm.toml` or `zrox.toml`):
//! * `enabled`: `"true"` (default) or `"false"` / `"0"` to disable the mod.
//! * `layout`: `"default"` (default), `"classic"`, or `"left-handed"`.
//! * `prompts`: `"true"` (default) or `"false"` / `"0"` to disable prompt token rewriting.
//! * `trace`: `"false"` (default) or `"true"` / `"1"` to log semantic action transitions.
//! * `bind_<action>`: override any individual binding (e.g. `bind_jump = "Space"`, `bind_weapon_wheel = "Tab"`).
//!
//! Environment variable overrides:
//! * `ZROX_KBM=0` disables both K&M input and prompt rewriting.
//! * `ZROX_KBM_LAYOUT=default|classic|left-handed` overrides `layout`.
//! * `ZROX_KBM_PROMPTS=0` disables prompt rewriting.
//! * `ZROX_KBM_TRACE=1` enables trace logging.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

mod kbm;
mod kbm_prompts;

use zrox::Mod;

zrox::register!(register);

fn is_disabled_str(s: &str) -> bool {
    let t = s.trim();
    t == "0" || t.eq_ignore_ascii_case("false") || t.eq_ignore_ascii_case("off")
}

fn is_enabled_str(s: &str) -> bool {
    let t = s.trim();
    t == "1" || t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("on")
}

fn register(m: &mut Mod) {
    m.description("Native semantic Keyboard & Mouse controls and dynamic K&M button prompts.")
        .author("Z-ROX");

    let env_kbm = zrox::host::env_var("ZROX_KBM");
    let env_layout = zrox::host::env_var("ZROX_KBM_LAYOUT");
    let env_prompts = zrox::host::env_var("ZROX_KBM_PROMPTS");
    let env_trace = zrox::host::env_var("ZROX_KBM_TRACE");

    let kbm_disabled = env_kbm.as_deref().is_some_and(is_disabled_str)
        || m.setting("enabled").is_some_and(is_disabled_str);
    if kbm_disabled {
        zrox::log!("kbm            disabled");
        return;
    }

    let layout = env_layout
        .as_deref()
        .or_else(|| m.setting("layout"))
        .map(kbm::Layout::parse)
        .unwrap_or_default();

    let mut bindings = kbm::KeyBindings::for_layout(layout);
    bindings.apply_settings(|key| m.setting(key));

    let trace = env_trace.as_deref().is_some_and(is_enabled_str)
        || m.setting("trace").is_some_and(is_enabled_str);

    let prompts_enabled = !env_prompts.as_deref().is_some_and(is_disabled_str)
        && !m.setting("prompts").is_some_and(is_disabled_str);

    let base = zrox::hooks::game_base();
    let size = zrox::hooks::game_size();
    if base == 0 || size == 0 {
        return;
    }

    // SAFETY: `base..base + size` is the mapped Scarlett 1.0.2.1 game image.
    if let Err(e) = unsafe { kbm::install(base, size, bindings, trace) } {
        zrox::log!("kbm            not installed: {e}");
    }

    if prompts_enabled {
        // SAFETY: `base..base + size` is the mapped Scarlett 1.0.2.1 game image.
        if let Err(e) = unsafe { kbm_prompts::install(base, size) } {
            zrox::log!("kbm prompts    not installed: {e}");
        }
    } else {
        zrox::log!("kbm prompts    disabled");
    }
}
