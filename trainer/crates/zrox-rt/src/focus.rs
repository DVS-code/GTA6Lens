//! Keep the local story character's Focus meter from losing charge.

use alloc::string::String;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use zrox_layout::game as g;

static ENABLED: AtomicBool = AtomicBool::new(false);
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

const PROLOGUE_LEN: usize = 15;
const VTABLE_FROM_METER: usize = 8;
const CALLBACK_IN_METER: usize = 0x18;
const OWNER_IN_METER: usize = 0x100;

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

pub fn set_enabled(value: bool) -> Result<(), String> {
    if value {
        imp::install()?;
    }
    ENABLED.store(value, Ordering::Release);
    Ok(())
}

fn filter_delta(delta: f32, enabled: bool, belongs_to_local_focus: bool) -> f32 {
    if enabled && belongs_to_local_focus && delta < 0.0 { 0.0 } else { delta }
}

fn local_focus(meter: usize) -> bool {
    let local = crate::engine::local_ped();
    let base = crate::hooks::game_base();
    let Some(object) = meter.checked_sub(VTABLE_FROM_METER) else { return false };
    let Some(end) = meter.checked_add(OWNER_IN_METER + size_of::<usize>()) else { return false };
    if local == 0 || base == 0 || !crate::sys::query(object)
        .is_some_and(|region| region.readable() && end <= region.base.saturating_add(region.size))
    {
        return false;
    }
    // SAFETY: the game passed this live meter, and the entire inspected range is readable.
    unsafe {
        core::ptr::read_unaligned(object as *const usize) == base + g::PLAYER_FOCUS_VTABLE as usize
            && core::ptr::read_unaligned((meter + CALLBACK_IN_METER) as *const usize)
                == base + g::PLAYER_FOCUS_CALLBACK.rva as usize
            && core::ptr::read_unaligned((meter + OWNER_IN_METER) as *const usize) == local
    }
}

extern "C" fn apply_delta(meter: usize, delta: f32, mode: u32) {
    let enabled = enabled();
    let delta = filter_delta(delta, enabled, enabled && delta < 0.0 && local_focus(meter));
    // SAFETY: installing the detour publishes the game's original trampoline before redirecting calls.
    let original: extern "C" fn(usize, f32, u32) = unsafe {
        core::mem::transmute(ORIGINAL.load(Ordering::Acquire))
    };
    original(meter, delta, mode);
}

pub fn uninstall() {
    ENABLED.store(false, Ordering::Release);
    imp::uninstall();
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod imp {
    use super::*;
    use core::ffi::c_void;

    const JMP: [u8; 6] = [0xff, 0x25, 0, 0, 0, 0];

    fn prologue() -> &'static [u8] {
        &g::PLAYER_FOCUS_DELTA.bytes[..PROLOGUE_LEN]
    }

    fn matches(addr: usize, bytes: &[u8]) -> bool {
        crate::sys::read_readable(addr, bytes.len()) == bytes
    }

    fn target(entry: usize) -> Option<usize> {
        matches(entry, &JMP).then(|| {
            let bytes = crate::sys::read_readable(entry + JMP.len(), size_of::<usize>());
            usize::from_le_bytes(bytes.try_into().unwrap_or([0; size_of::<usize>()]))
        }).filter(|&target| target != 0)
    }

    fn redirect(entry: usize, dest: usize) -> Result<(), String> {
        use crate::win32::{self, PAGE_EXECUTE_READWRITE};
        let api = win32::api().ok_or_else(|| String::from("host Win32 APIs unavailable"))?;
        let at = entry + JMP.len();
        let len = size_of::<usize>();
        let mut old = 0;
        // SAFETY: the entry is our already installed indirect jump. The game site is 16-aligned,
        // so its target field lies within one cache line. Keep the jump opcode intact.
        unsafe {
            if (api.virtual_protect)(at as *const c_void, len, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
                return Err(String::from("could not update the Focus hook target"));
            }
            core::ptr::write_unaligned(at as *mut usize, dest);
            let mut ignored = 0;
            (api.virtual_protect)(at as *const c_void, len, old, &mut ignored);
            (api.flush_instruction_cache)((api.get_current_process)(), entry as *const c_void, JMP.len() + len);
        }
        Ok(())
    }

    pub(super) fn install() -> Result<(), String> {
        let base = crate::hooks::game_base();
        if base == 0 {
            return Err(String::from("game image is unavailable"));
        }
        let entry = base + g::PLAYER_FOCUS_DELTA.rva as usize;
        if !matches(base + g::PLAYER_FOCUS_DRAIN.rva as usize, g::PLAYER_FOCUS_DRAIN.bytes)
            || !matches(base + g::PLAYER_FOCUS_CALLBACK.rva as usize, g::PLAYER_FOCUS_CALLBACK.bytes)
            || !matches(base + g::PLAYER_FOCUS_OWNER_READ.rva as usize, g::PLAYER_FOCUS_OWNER_READ.bytes)
        {
            return Err(String::from("the Focus routine differs from the verified build"));
        }
        let replacement = apply_delta as *const c_void;
        if target(entry) == Some(replacement as usize) && ORIGINAL.load(Ordering::Acquire) != 0 {
            return Ok(());
        }
        if matches(entry, g::PLAYER_FOCUS_DELTA.bytes) {
            // SAFETY: both the whole function signature and the 15-byte instruction boundary were
            // verified for this game image. VITrainer redirects away from this function on unload.
            if unsafe { crate::hooks::detour_prologue(
                base, crate::hooks::game_size(), g::PLAYER_FOCUS_DELTA.rva,
                prologue(), replacement, Some(&ORIGINAL),
            ) }?.is_some() {
                return Ok(());
            }
        } else if let Some(current) = target(entry) {
            // A prior VITrainer instance leaves its original trampoline in place on unload.
            if matches(current, prologue()) && target(current + PROLOGUE_LEN) == Some(entry + PROLOGUE_LEN) {
                ORIGINAL.store(current, Ordering::Release);
                return redirect(entry, replacement as usize);
            }
        }
        Err(String::from("the Focus routine is already modified"))
    }

    pub(super) fn uninstall() {
        let original = ORIGINAL.load(Ordering::Acquire);
        let base = crate::hooks::game_base();
        if original != 0 && base != 0 {
            let entry = base + g::PLAYER_FOCUS_DELTA.rva as usize;
            if target(entry) == Some(apply_delta as *const () as usize) {
                if let Err(error) = redirect(entry, original) {
                    crate::log!("Focus hook unload: {error}");
                }
            }
        }
    }
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
mod imp {
    use super::*;
    pub(super) fn install() -> Result<(), String> {
        Err(String::from("game image is unavailable"))
    }
    pub(super) fn uninstall() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppresses_only_negative_local_focus_updates() {
        assert_eq!(filter_delta(-0.5, true, true), 0.0);
        assert_eq!(filter_delta(0.5, true, true), 0.5);
        assert_eq!(filter_delta(-0.5, false, true), -0.5);
        assert_eq!(filter_delta(-0.5, true, false), -0.5);
        assert!(filter_delta(f32::NAN, true, true).is_nan());
    }
}
