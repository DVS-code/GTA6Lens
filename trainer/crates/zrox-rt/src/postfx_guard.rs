//! Switching off the game's vignette (the darkening of the screen edges), and the sun glare
//! darkening along the top of the screen.
//!
//! The post-effects setup ([`g::POSTFX_SETUP`], run once a frame, no arguments) reads the
//! vignette strength from the timecycle's current values ([`g::TIMECYCLE_CURRENT`], variable
//! [`g::TCVAR_VIGNETTE_INTENSITY`]); the timecycle works them out afresh every frame. While
//! [`set_vignette_off`] is on, this detour sets that strength to 0 just before the setup reads it,
//! so the game's own value comes back the moment it is switched on again. The top of the screen
//! band of both screen gradients (the timecycle's `postfx_grad_top_col_*` with its multiplier and
//! strength, and the second gradient's top band after it, strongest in bright, high sun) is set to
//! 1.0 (no tint) the same way while [`set_top_glare_off`] is on.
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
/// Whether the top of the screen gradient is switched off.
static TOP_GLARE_OFF: AtomicBool = AtomicBool::new(false);
/// Whether this runtime has suppressed the two nitrous post-effect triggers.
static NITROUS_TINT_OFF: AtomicBool = AtomicBool::new(false);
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

/// Switches the sun glare darkening along the top of the screen off (`true`) or back to the game's
/// (installs the detour the first time).
pub fn set_top_glare_off(off: bool) -> Result<(), alloc::string::String> {
    if off && TRAMPOLINE.load(Ordering::Acquire) == 0 {
        // SAFETY: called from the runtime's hook in a verified game.
        unsafe { imp::install()? };
    }
    TOP_GLARE_OFF.store(off, Ordering::Release);
    Ok(())
}

pub fn nitrous_tint_enabled() -> bool {
    !NITROUS_TINT_OFF.load(Ordering::Acquire)
}

/// Switches the nitrous post-effect at the two call sites that start it.
pub fn set_nitrous_tint_off(off: bool) -> Result<(), alloc::string::String> {
    if off == NITROUS_TINT_OFF.load(Ordering::Acquire) {
        return Ok(());
    }
    // SAFETY: the serialized mod dispatcher calls this inside a linked game.
    unsafe { imp::set_nitrous_tint_off(off)? };
    NITROUS_TINT_OFF.store(off, Ordering::Release);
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
    if TOP_GLARE_OFF.load(Ordering::Acquire) {
        let current = crate::link::game_addr(g::TIMECYCLE_CURRENT);
        // Both gradients' top band: colour, multiplier and strength.
        let ids = g::TCVAR_GRAD_TOP_COL.into_iter().chain([g::TCVAR_GRAD_TOP_SCALE, g::TCVAR_GRAD_TOP_MULT])
            .chain(g::TCVAR_GRAD2_TOP_COL).chain([g::TCVAR_GRAD2_TOP_SCALE, g::TCVAR_GRAD2_TOP_MULT]);
        for id in ids {
            // SAFETY: the timecycle's current values, a static array in the game image; the setup
            // reads them next (worked out afresh every frame, so the game's own come back).
            unsafe { core::ptr::write_volatile((current + 4 * id as usize) as *mut f32, 1.0) };
        }
    }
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

    pub unsafe fn set_nitrous_tint_off(off: bool) -> Result<(), String> {
        let base = crate::link::game_base();
        if base == 0 {
            return Err(String::from("game image unavailable"));
        }
        let sites = [g::NITROUS_POSTFX_START, g::NITROUS_POSTFX_TRANSITION];
        let branch_offset = 2;
        let expected = if off { 0x74 } else { 0xeb }; // je or jmp, same length and displacement
        let replacement = if off { 0xeb } else { 0x74 };
        for site in sites {
            let bytes = core::slice::from_raw_parts((base + site.rva as usize) as *const u8, site.bytes.len());
            if bytes[..branch_offset] != site.bytes[..branch_offset]
                || bytes[branch_offset] != expected
                || bytes[branch_offset + 1..] != site.bytes[branch_offset + 1..]
            {
                return Err(format!("unexpected code at {}", site.name));
            }
        }
        let stop = base + g::NITROUS_POSTFX_STOP.rva as usize;
        if off && core::slice::from_raw_parts(stop as *const u8, g::NITROUS_POSTFX_STOP.bytes.len()) != g::NITROUS_POSTFX_STOP.bytes {
            return Err(String::from("unexpected code in nitrous post-effect cleanup"));
        }
        let api = win32::api().ok_or_else(|| String::from("host Win32 APIs unavailable"))?;
        let first = base + sites[0].rva as usize + branch_offset;
        let second = base + sites[1].rva as usize + branch_offset;
        let len = second - first + 1;
        let mut old = 0;
        if (api.virtual_protect)(first as *const c_void, len, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return Err(String::from("couldn't change nitrous post-effect branches"));
        }
        // Both opcodes are single-byte writes. The following displacement and code stay valid.
        core::ptr::write_volatile(first as *mut u8, replacement);
        core::ptr::write_volatile(second as *mut u8, replacement);
        let mut unused = 0;
        (api.virtual_protect)(first as *const c_void, len, old, &mut unused);
        (api.flush_instruction_cache)((api.get_current_process)(), first as *const c_void, len);
        if off {
            let stop: extern "C" fn(u32, u32) = core::mem::transmute(stop);
            stop(0xB2DF_0F32, 0x17); // Vehicle_NitrousBoost, the vehicle boost source
        }
        Ok(())
    }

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
        TOP_GLARE_OFF.store(false, Ordering::Release);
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

    pub unsafe fn set_nitrous_tint_off(_off: bool) -> Result<(), String> {
        Err(String::from("no game on this platform"))
    }

    /// # Safety
    /// Never unsafe here: there is no game.
    pub unsafe fn install() -> Result<(), String> {
        let _ = super::hooked as extern "C" fn();
        Err(String::from("no game on this platform"))
    }

    pub fn uninstall() {
        super::OFF.store(false, core::sync::atomic::Ordering::Release);
        super::TOP_GLARE_OFF.store(false, core::sync::atomic::Ordering::Release);
    }
}

pub use imp::uninstall;
