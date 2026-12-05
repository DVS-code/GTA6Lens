//! On-screen Keyboard & Mouse key-hint substitution for GTA VI (Scarlett 1.0.2.1).
//!
//! Hooks `TEXT_GET_STRING` (`0x010F_BF80`) and rewrites RAGE `~INPUT_*~`, `~PAD_*~`,
//! and `~INPUTGROUP_*~` button prompt tokens into the active Keyboard & Mouse binding
//! (e.g. `[F]`, `[Space]`, `[Tab]`, `[Q]`, `[R]`, `[LMB]`, `[RMB]`, `[W]`, `[S]`).
//!
//! Automatically switches back to native Xbox glyphs whenever a physical controller
//! is used (`kbm::is_kbm_active()`).

use alloc::string::String;

use crate::kbm::{Bind, KeyBindings, Layout, PlayContext};

/// Maps a single RAGE prompt token (`INPUT_*`, `PAD_*`, or `INPUTGROUP_*`) to the
/// currently bound Keyboard & Mouse key label for `(bindings, ctx)`.
fn label_for_single_token(
    token: &str,
    b: &KeyBindings,
    ctx: PlayContext,
) -> Option<&'static str> {
    let mv_all = if (b.move_forward, b.move_back, b.move_left, b.move_right)
        == (Bind::W, Bind::S, Bind::A, Bind::D)
    {
        "WASD"
    } else if (b.move_forward, b.move_back, b.move_left, b.move_right)
        == (Bind::Up, Bind::Down, Bind::Left, Bind::Right)
    {
        "Arrows"
    } else {
        b.move_forward.label().unwrap_or("Move")
    };

    let melee_label = if b.layout == Layout::Default && b.melee_attack == Bind::V {
        b.shoot.label()
    } else if b.layout == Layout::LeftHanded && b.melee_attack == Bind::Enter {
        b.shoot.label()
    } else {
        b.melee_attack.label()
    };

    let grapple_label = if b.layout == Layout::LeftHanded {
        b.melee_attack.label()
    } else {
        b.enter_vehicle.label()
    };

    let phone_open_label = if b.phone_up == Bind::Up && b.phone_open == Bind::T {
        Some("Up / T")
    } else {
        b.phone_open.label().or_else(|| b.phone_up.label())
    };

    match token {
        // --- Input groups ---
        "INPUTGROUP_MOVE"
        | "INPUTGROUP_SCRIPT_LSTICK_ALL"
        | "INPUTGROUP_FRONTEND_LSTICK_ALL" => Some(mv_all),
        "INPUTGROUP_LOOK"
        | "INPUTGROUP_WHEEL"
        | "INPUTGROUP_SCRIPT_RSTICK_ALL"
        | "INPUTGROUP_FRONTEND_RSTICK_ALL" => Some("Mouse"),
        "INPUTGROUP_SCRIPT_DPAD_ALL" | "INPUTGROUP_FRONTEND_DPAD_ALL" => Some("Arrows"),
        "INPUTGROUP_SCRIPT_DPAD_UD" | "INPUTGROUP_FRONTEND_DPAD_UD" => Some("Up/Down"),
        "INPUTGROUP_SCRIPT_DPAD_LR" | "INPUTGROUP_FRONTEND_DPAD_LR" => Some("Left/Right"),

        // --- Combat / Mouse ---
        "INPUT_ATTACK" | "INPUT_ATTACK2" => b.shoot.label(),
        "INPUT_AIM" | "INPUT_ACCURATE_AIM" => b.aim.label(),
        "INPUT_RELOAD" => b.reload.label(),
        "INPUT_MELEE_ATTACK"
        | "INPUT_MELEE_ATTACK_LIGHT"
        | "INPUT_MELEE_ATTACK_HEAVY"
        | "INPUT_MELEE_ATTACK1"
        | "INPUT_MELEE_ATTACK2" => melee_label,
        "INPUT_MELEE_BLOCK" => b.melee_block.label(),
        "INPUT_MELEE_GRAPPLE" | "INPUT_MELEE_ATTACK_ALTERNATE" => grapple_label,
        "INPUT_INTERACT_LOCKON" => b.aim.label(),
        "INPUT_AIM_SWITCH_SHOULDER" | "INPUT_SWITCH_SHOULDER" => b.switch_shoulder.label(),
        "INPUT_QUICK_SWAP_WEAPON" => b.enter_vehicle.label(),
        "INPUT_SNIPER_ZOOM_IN"
        | "INPUT_SNIPER_ZOOM_IN_ONLY"
        | "INPUT_SNIPER_ZOOM_IN_SECONDARY"
        | "INPUT_SELECT_NEXT_WEAPON"
        | "INPUT_NEXT_WEAPON" => b.sniper_zoom_in.label(),
        "INPUT_SNIPER_ZOOM_OUT"
        | "INPUT_SNIPER_ZOOM_OUT_ONLY"
        | "INPUT_SNIPER_ZOOM_OUT_SECONDARY"
        | "INPUT_SELECT_PREV_WEAPON"
        | "INPUT_PREV_WEAPON" => b.sniper_zoom_out.label(),
        "INPUT_SNIPER_ZOOM" => {
            if b.sniper_zoom_in == Bind::WheelUp && b.sniper_zoom_out == Bind::WheelDown {
                Some("Scroll")
            } else {
                b.sniper_zoom_in.label()
            }
        }

        // --- On-foot / Swimming / Parachute ---
        "INPUT_MOVE_UP_ONLY" => b.move_forward.label(),
        "INPUT_MOVE_DOWN_ONLY" => b.move_back.label(),
        "INPUT_MOVE_LEFT_ONLY" => b.move_left.label(),
        "INPUT_MOVE_RIGHT_ONLY" => b.move_right.label(),
        "INPUT_JUMP" | "INPUT_CLIMB" => b.jump.label(),
        "INPUT_SPRINT" => b.sprint.label(),
        "INPUT_DUCK" => b.crouch.label(),
        "INPUT_DIVE" => b.dive.label(),
        "INPUT_COVER" => b.cover.label(),
        "INPUT_OPEN_WHEEL_MENU" | "INPUT_SELECT_WEAPON" | "INPUT_WEAPON_WHEEL_NEXT" => {
            b.weapon_wheel.label()
        }
        "INPUT_LOOK_BEHIND" => b.look_behind.label(),
        "INPUT_CONTEXT" | "INPUT_CONTEXT_SECONDARY" | "INPUT_TALK" => b.interact.label(),
        "INPUT_ENTER" | "INPUT_PICKUP" | "INPUT_PARACHUTE_DETACH" => b.enter_vehicle.label(),
        "INPUT_PARACHUTE_DEPLOY" => b.jump.label(),
        "INPUT_PARACHUTE_BRAKE_LEFT" => {
            if b.layout == Layout::LeftHanded {
                Some("Num4")
            } else {
                b.cover.label()
            }
        }
        "INPUT_PARACHUTE_BRAKE_RIGHT" => {
            if b.layout == Layout::LeftHanded {
                Some("Num6")
            } else {
                b.interact.label()
            }
        }
        "INPUT_DETONATE" => b.special.label(),
        "INPUT_NEXT_CAMERA" => b.camera_switch.label(),

        // --- Vehicle / Bicycle ---
        "INPUT_VEH_ACCELERATE" | "INPUT_VEH_MOVE_UP_ONLY" => b.veh_accel.label(),
        "INPUT_VEH_BRAKE" | "INPUT_VEH_MOVE_DOWN_ONLY" => b.veh_brake.label(),
        "INPUT_VEH_MOVE_LEFT_ONLY" => b.veh_steer_left.label(),
        "INPUT_VEH_MOVE_RIGHT_ONLY" => b.veh_steer_right.label(),
        "INPUT_VEH_HANDBRAKE" => b.veh_handbrake.label(),
        "INPUT_VEH_EXIT" => b.enter_vehicle.label(),
        "INPUT_VEH_AIM" | "INPUT_VEH_PASSENGER_AIM" => b.veh_aim.label(),
        "INPUT_VEH_ATTACK"
        | "INPUT_VEH_ATTACK2"
        | "INPUT_VEH_PASSENGER_ATTACK"
        | "INPUT_VEH_GUN_TRIGGER" => b.veh_shoot.label(),
        "INPUT_VEH_SELECT_NEXT_WEAPON" | "INPUT_VEH_SELECT_PREV_WEAPON" => {
            b.veh_weapon_cycle.label()
        }
        "INPUT_VEH_HORN" => b.veh_horn.label(),
        "INPUT_VEH_HEADLIGHT" => b.veh_headlights.label(),
        "INPUT_VEH_DUCK" => b.veh_melee.label(),
        "INPUT_VEH_LOOK_BEHIND" => b.veh_look_behind.label(),
        "INPUT_VEH_INDICATOR_LEFT" => b.veh_indicator_left.label(),
        "INPUT_VEH_INDICATOR_RIGHT" => b.veh_indicator_right.label(),
        "INPUT_VEH_PUSHBIKE_SPRINT" | "INPUT_VEH_PUSHBIKE_PEDAL" => b.sprint.label(),
        "INPUT_VEH_PUSHBIKE_FRONT_BRAKE" => {
            if b.layout == Layout::Classic {
                b.veh_aim.label()
            } else {
                b.veh_handbrake.label()
            }
        }
        "INPUT_VEH_RADIO_WHEEL" | "INPUT_VEH_NEXT_RADIO" => b.veh_radio_next.label(),
        "INPUT_VEH_PREV_RADIO" => b.veh_radio_prev.label().or_else(|| b.veh_radio_next.label()),

        // --- Global / Phone / Menus ---
        "INPUT_MAP" | "INPUT_HUD_SPECIAL" | "INPUT_MULTIPLAYER_INFO" => b.map.label(),
        "INPUT_PHONE" => phone_open_label,
        "INPUT_PHONE_SELECT" | "INPUT_CELLPHONE_SELECT" => {
            b.phone_accept.label().or_else(|| b.menu_select.label())
        }
        "INPUT_PHONE_CANCEL" | "INPUT_CELLPHONE_CANCEL" => {
            b.phone_back.label().or_else(|| b.menu_back.label())
        }
        "INPUT_PHONE_UP" | "INPUT_CELLPHONE_UP" => b.phone_up.label().or(Some("Up")),
        "INPUT_PHONE_DOWN" | "INPUT_CELLPHONE_DOWN" => b.phone_down.label().or(Some("Down")),
        "INPUT_PHONE_LEFT" | "INPUT_CELLPHONE_LEFT" => b.phone_left.label().or(Some("Left")),
        "INPUT_PHONE_RIGHT" | "INPUT_CELLPHONE_RIGHT" => b.phone_right.label().or(Some("Right")),
        "INPUT_CHARACTER_WHEEL" | "INPUT_SELECT_CHARACTER_MICHAEL" => b.character_wheel.label(),
        "INPUT_FRONTEND_PAUSE" | "INPUT_FRONTEND_PAUSE_ALTERNATE" => b.pause.label(),
        "INPUT_FRONTEND_ACCEPT" | "INPUT_SKIP_CUTSCENE" => b.menu_select.label(),
        "INPUT_FRONTEND_CANCEL" => b.menu_back.label(),
        "INPUT_FRONTEND_UP" | "INPUT_GAME_MENU_UP" => b.phone_up.label().or(Some("Up")),
        "INPUT_FRONTEND_DOWN" | "INPUT_GAME_MENU_DOWN" => b.phone_down.label().or(Some("Down")),
        "INPUT_FRONTEND_LEFT" | "INPUT_GAME_MENU_LEFT" => b.phone_left.label().or(Some("Left")),
        "INPUT_FRONTEND_RIGHT" | "INPUT_GAME_MENU_RIGHT" => b.phone_right.label().or(Some("Right")),
        "INPUT_FRONTEND_X" => b.reload.label(),
        "INPUT_FRONTEND_Y" => b.enter_vehicle.label(),
        "INPUT_FRONTEND_LB" => b.weapon_wheel.label(),
        "INPUT_FRONTEND_RB" => b.cover.label(),

        // --- Script pad aliases & raw Xbox PAD_* tokens (context-sensitive!) ---
        "PAD_A" | "PAD_A_BUTTON" | "INPUT_SCRIPT_RDOWN" => match ctx {
            PlayContext::Menu => b.menu_select.label(),
            PlayContext::OnFoot { .. } => b.jump.label(),
            PlayContext::Vehicle { .. } => b.veh_handbrake.label(),
        },
        "PAD_B" | "PAD_B_BUTTON" | "INPUT_SCRIPT_RRIGHT" => match ctx {
            PlayContext::Menu => b.menu_back.label(),
            PlayContext::OnFoot { .. } => b.crouch.label(),
            PlayContext::Vehicle { .. } => b.menu_back.label(),
        },
        "PAD_X" | "PAD_X_BUTTON" | "INPUT_SCRIPT_RLEFT" => match ctx {
            PlayContext::Menu => b.reload.label(),
            PlayContext::OnFoot { armed: true, .. } => b.reload.label(),
            PlayContext::OnFoot { armed: false, .. } => b.aim.label(),
            PlayContext::Vehicle { .. } => b.veh_weapon_cycle.label(),
        },
        "PAD_Y" | "PAD_Y_BUTTON" | "INPUT_SCRIPT_RUP" => b.enter_vehicle.label(),
        "PAD_LB" | "PAD_L1" | "INPUT_SCRIPT_LB" => match ctx {
            PlayContext::Vehicle { .. } => b.veh_aim.label(),
            PlayContext::Menu | PlayContext::OnFoot { .. } => b.weapon_wheel.label(),
        },
        "PAD_RB" | "PAD_R1" | "INPUT_SCRIPT_RB" => match ctx {
            PlayContext::Vehicle { .. } => b.veh_shoot.label(),
            PlayContext::Menu | PlayContext::OnFoot { .. } => b.cover.label(),
        },
        "PAD_LT" | "PAD_L2" | "INPUT_SCRIPT_LT" => match ctx {
            PlayContext::Vehicle { .. } => b.veh_brake.label(),
            PlayContext::Menu | PlayContext::OnFoot { .. } => b.aim.label(),
        },
        "PAD_RT" | "PAD_R2" | "INPUT_SCRIPT_RT" => match ctx {
            PlayContext::Vehicle { .. } => b.veh_accel.label(),
            PlayContext::Menu | PlayContext::OnFoot { .. } => b.shoot.label(),
        },
        "PAD_LS" | "PAD_L3" | "PAD_LSTICK" | "INPUT_SCRIPT_LS" => match ctx {
            PlayContext::Vehicle { .. } => b.veh_horn.label(),
            PlayContext::Menu | PlayContext::OnFoot { .. } => b.sprint.label(),
        },
        "PAD_RS" | "PAD_R3" | "PAD_RSTICK" | "INPUT_SCRIPT_RS" => match ctx {
            PlayContext::Vehicle { .. } => b.veh_look_behind.label(),
            PlayContext::Menu | PlayContext::OnFoot { .. } => b.look_behind.label(),
        },
        "PAD_DPAD_UP" | "PAD_UP" | "INPUT_SCRIPT_PAD_UP" => match ctx {
            PlayContext::Menu => b.phone_up.label().or(Some("Up")),
            PlayContext::OnFoot { .. } | PlayContext::Vehicle { .. } => phone_open_label,
        },
        "PAD_DPAD_DOWN" | "PAD_DOWN" | "INPUT_SCRIPT_PAD_DOWN" => match ctx {
            PlayContext::Menu => b.phone_down.label().or(Some("Down")),
            PlayContext::OnFoot { .. } | PlayContext::Vehicle { .. } => b.character_wheel.label(),
        },
        "PAD_DPAD_LEFT" | "PAD_LEFT" | "INPUT_SCRIPT_PAD_LEFT" => match ctx {
            PlayContext::Menu => b.phone_left.label().or(Some("Left")),
            PlayContext::OnFoot { .. } | PlayContext::Vehicle { .. } => b.special.label(),
        },
        "PAD_DPAD_RIGHT" | "PAD_RIGHT" | "INPUT_SCRIPT_PAD_RIGHT" => match ctx {
            PlayContext::Menu => b.phone_right.label().or(Some("Right")),
            PlayContext::OnFoot { .. } => b.interact.label(),
            PlayContext::Vehicle { .. } => b.veh_headlights.label(),
        },
        "PAD_START" | "PAD_MENU" => b.pause.label(),
        "PAD_BACK" | "PAD_SELECT" | "PAD_VIEW" => b.map.label(),

        _ => None,
    }
}

/// Resolves a `~...~` inner token (which may contain `|` fallback alternatives like
/// `INPUT_ENTER|INPUT_VEH_EXIT`) to a key label if any candidate is recognized.
fn label_for_token(raw_token: &str, bindings: &KeyBindings, ctx: PlayContext) -> Option<&'static str> {
    if !(raw_token.starts_with("INPUT_")
        || raw_token.starts_with("PAD_")
        || raw_token.starts_with("INPUTGROUP_"))
    {
        return None;
    }
    for part in raw_token.split('|') {
        if let Some(label) = label_for_single_token(part.trim(), bindings, ctx) {
            return Some(label);
        }
    }
    None
}

/// Rewrites any recognized `~INPUT_*~` / `~PAD_*~` / `~INPUTGROUP_*~` tokens in `input`
/// into `[Key]` labels. Returns `None` if no token was rewritten (avoiding allocation).
#[allow(dead_code)]
fn rewrite_prompt(input: &str, bindings: &KeyBindings, ctx: PlayContext) -> Option<String> {
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut out: Option<String> = None;

    while i < bytes.len() {
        if bytes[i] == b'~' {
            if let Some(rel_end) = bytes[i + 1..].iter().position(|&b| b == b'~') {
                let end = i + 1 + rel_end;
                let token = &input[i + 1..end];
                if let Some(label) = label_for_token(token, bindings, ctx) {
                    let buf = out.get_or_insert_with(|| {
                        let mut s = String::with_capacity(input.len());
                        s.push_str(&input[..i]);
                        s
                    });
                    buf.push('[');
                    buf.push_str(label);
                    buf.push(']');
                    i = end + 1;
                    continue;
                }
                if let Some(buf) = out.as_mut() {
                    buf.push_str(&input[i..=end]);
                }
                i = end + 1;
                continue;
            }
        }
        if let Some(buf) = out.as_mut() {
            let ch = input[i..].chars().next().unwrap();
            buf.push(ch);
            i += ch.len_utf8();
        } else {
            i += 1;
        }
    }

    out
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod runtime {
    use super::*;
    use alloc::vec::Vec;
    use core::ffi::c_void;
    use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

    use crate::kbm;
    use zrox::hooks::detour_prologue;
    use zrox::host::Mutex;

    /// Verified Scarlett 1.0.2.1 RVA of `TEXT_GET_STRING(label: u32, empty_if_missing: u32) -> *const u8`.
    const TEXT_GET_STRING_RVA: u32 = 0x010F_BF80;

    /// Verified 14-byte position-independent prologue of `TEXT_GET_STRING`:
    ///   sub rsp, 0x28
    ///   mov r8d, edx
    ///   mov edx, ecx
    ///   lea rcx, [rsp + 0x20]
    const TEXT_GET_STRING_PROLOGUE: [u8; 14] = [
        0x48, 0x83, 0xEC, 0x28, 0x41, 0x89, 0xD0, 0x89, 0xCA, 0x48, 0x8D, 0x4C, 0x24, 0x20,
    ];

    const MAX_SCAN_BYTES: usize = 4096;
    const RING_SLOTS: usize = 32;

    static ORIG_TEXT_GET_STRING: AtomicUsize = AtomicUsize::new(0);
    static TRACE_LOGGED: AtomicU32 = AtomicU32::new(0);

    struct PromptRing {
        slots: [Vec<u8>; RING_SLOTS],
        next: usize,
    }

    impl PromptRing {
        const fn new() -> Self {
            Self {
                slots: [const { Vec::new() }; RING_SLOTS],
                next: 0,
            }
        }

        fn store(&mut self, text: &str) -> *const u8 {
            let slot = &mut self.slots[self.next];
            self.next = (self.next + 1) % RING_SLOTS;
            slot.clear();
            slot.reserve(text.len() + 1);
            slot.extend_from_slice(text.as_bytes());
            slot.push(0);
            slot.as_ptr()
        }
    }

    static RING: Mutex<PromptRing> = Mutex::new(PromptRing::new());

    unsafe extern "system" fn hook_text_get_string(label: u32, empty_if_missing: u32) -> *const u8 {
        let tramp = ORIG_TEXT_GET_STRING.load(Ordering::Acquire);
        if tramp == 0 {
            return core::ptr::null();
        }
        let orig: unsafe extern "system" fn(u32, u32) -> *const u8 = core::mem::transmute(tramp);
        let ptr = orig(label, empty_if_missing);
        if ptr.is_null() || !kbm::is_kbm_active() {
            return ptr;
        }

        // Fast-path scan: find NUL within MAX_SCAN_BYTES and check for '~'.
        let mut len = 0usize;
        let mut has_tilde = false;
        while len < MAX_SCAN_BYTES {
            let b = *ptr.add(len);
            if b == 0 {
                break;
            }
            if b == b'~' {
                has_tilde = true;
            }
            len += 1;
        }
        if !has_tilde || len == 0 || len == MAX_SCAN_BYTES {
            return ptr;
        }

        let bytes = core::slice::from_raw_parts(ptr, len);
        let Ok(text) = core::str::from_utf8(bytes) else {
            return ptr;
        };

        let bindings = kbm::active_bindings();
        let ctx = kbm::current_context();
        let Some(rewritten) = rewrite_prompt(text, &bindings, ctx) else {
            return ptr;
        };

        if kbm::trace_enabled() && TRACE_LOGGED.fetch_add(1, Ordering::Relaxed) < 64 {
            zrox::log!("kbm prompts    {label:#010x}: {text:?} -> {rewritten:?}");
        }

        RING.lock().store(&rewritten)
    }

    pub unsafe fn install(image_base: usize, image_size: usize) -> Result<(), String> {
        let installed = detour_prologue(
            image_base,
            image_size,
            TEXT_GET_STRING_RVA,
            &TEXT_GET_STRING_PROLOGUE,
            hook_text_get_string as *const c_void,
            Some(&ORIG_TEXT_GET_STRING),
        )?;
        if installed.is_some() {
            zrox::log!("kbm prompts    TEXT_GET_STRING hooked ({TEXT_GET_STRING_RVA:#x})");
        }
        Ok(())
    }
}

/// Installs the `TEXT_GET_STRING` detour for on-screen Keyboard & Mouse prompt substitution.
///
/// # Safety
/// `image_base..image_base + image_size` must be the mapped Scarlett 1.0.2.1 game image.
pub unsafe fn install(image_base: usize, image_size: usize) -> Result<(), String> {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        runtime::install(image_base, image_size)
    }
    #[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
    {
        let _ = (image_base, image_size);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_on_foot_and_vehicle_prompts_by_context() {
        let def = KeyBindings::for_layout(Layout::Default);
        let foot = PlayContext::OnFoot {
            armed: true,
            scoped: false,
        };
        let unarmed = PlayContext::OnFoot {
            armed: false,
            scoped: false,
        };
        let veh = PlayContext::Vehicle {
            is_driver: true,
            vehicle_kind: 0,
        };

        assert_eq!(
            rewrite_prompt("Press ~INPUT_ENTER~ to enter", &def, foot).as_deref(),
            Some("Press [F] to enter")
        );
        assert_eq!(
            rewrite_prompt("~r~Hold ~INPUT_OPEN_WHEEL_MENU~ for Loadout~s~", &def, foot).as_deref(),
            Some("~r~Hold [Tab] for Loadout~s~")
        );
        assert_eq!(
            rewrite_prompt("Tap ~PAD_X~ to break free", &def, unarmed).as_deref(),
            Some("Tap [RMB] to break free")
        );
        assert_eq!(
            rewrite_prompt("Press ~PAD_X~ to reload", &def, foot).as_deref(),
            Some("Press [R] to reload")
        );
        assert_eq!(
            rewrite_prompt(
                "~PAD_RT~ Accelerate  ~PAD_LT~ Brake  ~PAD_RB~ Shoot  ~PAD_LB~ Aim",
                &def,
                veh
            )
            .as_deref(),
            Some("[W] Accelerate  [S] Brake  [LMB] Shoot  [RMB] Aim")
        );
    }

    #[test]
    fn preserves_non_input_tags_and_skips_plain_strings() {
        let def = KeyBindings::for_layout(Layout::Default);
        let foot = PlayContext::OnFoot {
            armed: false,
            scoped: false,
        };
        assert_eq!(rewrite_prompt("Plain subtitle text", &def, foot), None);
        assert_eq!(
            rewrite_prompt("~r~Wanted~s~ ~BLIP_POLICE~ ~n~Run!", &def, foot),
            None
        );
    }

    #[test]
    fn respects_left_handed_and_classic_layouts() {
        let lh = KeyBindings::for_layout(Layout::LeftHanded);
        let classic = KeyBindings::for_layout(Layout::Classic);
        let foot = PlayContext::OnFoot {
            armed: false,
            scoped: false,
        };
        assert_eq!(
            rewrite_prompt(
                "~INPUT_COVER~ Cover, ~INPUT_DUCK~ Crouch, ~INPUT_OPEN_WHEEL_MENU~ Wheel",
                &lh,
                foot
            )
            .as_deref(),
            Some("[RAlt] Cover, [RCtrl] Crouch, [Backspace] Wheel")
        );
        assert_eq!(
            rewrite_prompt("~INPUT_DUCK~ Crouch", &classic, foot).as_deref(),
            Some("[Ctrl] Crouch")
        );
    }

    #[test]
    fn reflects_custom_rebound_keys_in_prompts() {
        let mut custom = KeyBindings::for_layout(Layout::Default);
        custom.apply_settings(|k| match k {
            "bind_jump" => Some("G"),
            "bind_weapon_wheel" => Some("V"),
            "bind_reload" => Some("Mouse4"),
            _ => None,
        });
        let foot = PlayContext::OnFoot {
            armed: true,
            scoped: false,
        };
        assert_eq!(
            rewrite_prompt(
                "Press ~INPUT_JUMP~ to jump, ~INPUT_OPEN_WHEEL_MENU~ for wheel, ~INPUT_RELOAD~ to reload",
                &custom,
                foot
            )
            .as_deref(),
            Some("Press [G] to jump, [V] for wheel, [Mouse4] to reload")
        );
    }

    #[test]
    fn handles_pipe_fallback_tokens() {
        let def = KeyBindings::for_layout(Layout::Default);
        let foot = PlayContext::OnFoot {
            armed: false,
            scoped: false,
        };
        assert_eq!(
            rewrite_prompt("Press ~INPUT_UNKNOWN|INPUT_ENTER~", &def, foot).as_deref(),
            Some("Press [F]")
        );
    }
}
