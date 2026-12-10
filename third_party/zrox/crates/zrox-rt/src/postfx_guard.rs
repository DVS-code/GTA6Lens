//! Switching off the game's vignette (the darkening of the screen edges).
//!
//! The post-effects setup ([`g::POSTFX_SETUP`], run once a frame, no arguments) reads the
//! vignette strength from the timecycle's current values ([`g::TIMECYCLE_CURRENT`], variable
//! [`g::TCVAR_VIGNETTE_INTENSITY`]); the timecycle works them out afresh every frame. While
//! [`set_vignette_off`] is on, this detour sets that strength to 0 just before the setup reads it,
//! so the game's own value comes back the moment it is switched on again.
//!
//! [`uninstall`] points the function back at the game's own code (through the trampoline); a later
//! copy of the runtime finds it so and takes it over.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

#[allow(unused_imports)]
use zrox_layout::game as g;

/// The game's own post-effects setup (the moved prologue, then a jump back).
static TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
/// Whether the vignette is switched off.
static OFF: AtomicBool = AtomicBool::new(false);
/// How many times the setup ran through the detour, and the strengths it found there the last
/// time (the timecycle's, and the override's), as `f32` bits: for the log.
static CALLS: AtomicUsize = AtomicUsize::new(0);
static SEEN_STRENGTH: AtomicU32 = AtomicU32::new(0);
static SEEN_OVERRIDE: AtomicU32 = AtomicU32::new(0);
/// An override strength the game had set, taken away while the vignette is off (bits; 0: none).
static SAVED_OVERRIDE: AtomicU32 = AtomicU32::new(0);

/// The bytes moved to the trampoline: `push r15; push r14; push r13; push r12; push rsi; push rdi;
/// push rbp; push rbx; mov eax, 0x99A8` (whole instructions, none rip-relative).
#[allow(dead_code)]
const PROLOGUE: usize = 17;

/// Switches the vignette off (`true`) or back to the game's (installs the detour the first time).
pub fn set_vignette_off(off: bool) -> Result<(), alloc::string::String> {
    if off && TRAMPOLINE.load(Ordering::Acquire) == 0 {
        // SAFETY: called from the runtime's hook in a verified game.
        unsafe { imp::install()? };
    }
    OFF.store(off, Ordering::Release);
    if !off {
        // Give back an override strength the game had set, unless it set a new one meanwhile.
        let saved = SAVED_OVERRIDE.swap(0, Ordering::AcqRel);
        if saved != 0 && TRAMPOLINE.load(Ordering::Acquire) != 0 {
            let at = crate::link::game_addr(g::POSTFX_VIGNETTE_OVERRIDE);
            // SAFETY: a static `f32` in the game image.
            unsafe {
                if core::ptr::read_volatile(at as *const f32) <= 0.0 {
                    core::ptr::write_volatile(at as *mut f32, f32::from_bits(saved));
                }
            }
        }
    }
    Ok(())
}

/// How many times the post-effects setup ran through the detour, and the vignette strengths it
/// found the last time it ran with the vignette off: the timecycle's and the override's.
pub fn seen() -> (usize, f32, f32) {
    (
        CALLS.load(Ordering::Relaxed),
        f32::from_bits(SEEN_STRENGTH.load(Ordering::Relaxed)),
        f32::from_bits(SEEN_OVERRIDE.load(Ordering::Relaxed)),
    )
}

extern "C" fn hooked() {
    CALLS.fetch_add(1, Ordering::Relaxed);
    if OFF.load(Ordering::Acquire) {
        let at = crate::link::game_addr(g::TIMECYCLE_CURRENT) + 4 * g::TCVAR_VIGNETTE_INTENSITY as usize;
        let over = crate::link::game_addr(g::POSTFX_VIGNETTE_OVERRIDE);
        // SAFETY: the timecycle's current values and the override, statics in the game image.
        unsafe {
            SEEN_STRENGTH.store(core::ptr::read_volatile(at as *const f32).to_bits(), Ordering::Relaxed);
            core::ptr::write_volatile(at as *mut f32, 0.0);
            let o = core::ptr::read_volatile(over as *const f32);
            SEEN_OVERRIDE.store(o.to_bits(), Ordering::Relaxed);
            if o > 0.0 {
                // The override wins over the timecycle: take it away too (and keep it to give back).
                SAVED_OVERRIDE.store(o.to_bits(), Ordering::Release);
                core::ptr::write_volatile(over as *mut f32, 0.0);
            }
        }
    }
    let t = TRAMPOLINE.load(Ordering::Acquire);
    // SAFETY: the trampoline runs the game's own function (it takes no arguments).
    let original: extern "C" fn() = unsafe { core::mem::transmute(t) };
    original();
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod imp {
    use super::*;
    use crate::win32::{self, PAGE_EXECUTE_READWRITE};
    use alloc::format;
    use alloc::string::String;
    use core::ffi::c_void;

    /// `jmp qword ptr [rip + 0]` and where its target sits.
    const RELAY: [u8; 6] = [0xFF, 0x25, 0, 0, 0, 0];
    const TARGET_AT: usize = 6;

    fn prologue() -> &'static [u8] {
        &g::POSTFX_SETUP.bytes[..PROLOGUE]
    }

    unsafe fn set_entry_target(entry: usize, to: usize) -> Result<(), String> {
        let api = win32::api().ok_or_else(|| String::from("host Win32 APIs unavailable"))?;
        let at = entry + TARGET_AT;
        let mut old = 0u32;
        if (api.virtual_protect)(at as *const c_void, 8, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return Err(format!("VirtualProtect at {at:#x} failed"));
        }
        core::ptr::write_volatile(at as *mut u64, to as u64);
        let mut unused = 0u32;
        (api.virtual_protect)(at as *const c_void, 8, old, &mut unused);
        (api.flush_instruction_cache)((api.get_current_process)(), entry as *const c_void, 16);
        Ok(())
    }

    /// Whether `t` is a trampoline for this function: the moved prologue, then a jump to the rest.
    unsafe fn is_trampoline(t: usize, entry: usize) -> bool {
        let need = PROLOGUE + RELAY.len() + 8;
        if t == 0 || !crate::sys::query(t).is_some_and(|r| r.readable() && r.base.saturating_add(r.size) >= t + need) {
            return false;
        }
        let moved = core::slice::from_raw_parts(t as *const u8, PROLOGUE);
        let jmp = core::slice::from_raw_parts((t + PROLOGUE) as *const u8, RELAY.len());
        let back = core::ptr::read_unaligned((t + PROLOGUE + TARGET_AT) as *const u64) as usize;
        moved == prologue() && jmp == RELAY && back == entry + PROLOGUE
    }

    /// Detours the post-effects setup, or takes over the detour a copy loaded before left behind.
    ///
    /// # Safety
    /// Inside the hook, in a verified game.
    pub unsafe fn install() -> Result<(), String> {
        let base = crate::hooks::game_base();
        if base == 0 {
            return Err(String::from("not linked"));
        }
        let entry = base + g::POSTFX_SETUP.rva as usize;
        let head = core::slice::from_raw_parts(entry as *const u8, PROLOGUE);
        if head == prologue() {
            let t = crate::hooks::detour_prologue(
                base,
                crate::hooks::game_size(),
                g::POSTFX_SETUP.rva,
                prologue(),
                hooked as *const c_void,
                Some(&TRAMPOLINE),
            )?;
            return if t.is_some() { Ok(()) } else { Err(String::from("the function was changed by someone else")) };
        }
        if head[..RELAY.len()] == RELAY {
            let current = core::ptr::read_unaligned((entry + TARGET_AT) as *const u64) as usize;
            if is_trampoline(current, entry) {
                TRAMPOLINE.store(current, Ordering::Release);
                return set_entry_target(entry, hooked as usize);
            }
            return Err(format!("the function already jumps to {current:#x}, not a trampoline of ours"));
        }
        Err(String::from("the function's code isn't what this build has"))
    }

    /// Points the function back at the game's own code (through the trampoline).
    pub fn uninstall() {
        OFF.store(false, Ordering::Release);
        let t = TRAMPOLINE.load(Ordering::Acquire);
        let base = crate::hooks::game_base();
        if t != 0 && base != 0 {
            let entry = base + g::POSTFX_SETUP.rva as usize;
            // SAFETY: our own detour's entry; the trampoline stays mapped with this image.
            let _ = unsafe { set_entry_target(entry, t) };
        }
    }
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
mod imp {
    use alloc::string::String;

    /// # Safety
    /// Never unsafe here: there is no game.
    pub unsafe fn install() -> Result<(), String> {
        let _ = super::hooked as extern "C" fn();
        Err(String::from("no game on this platform"))
    }

    pub fn uninstall() {
        super::OFF.store(false, core::sync::atomic::Ordering::Release);
    }
}

pub use imp::uninstall;
