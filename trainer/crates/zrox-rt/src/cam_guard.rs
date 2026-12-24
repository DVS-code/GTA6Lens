//! Keeping script cameras on screen.
//!
//! The game counts which scripts want script cameras shown: when the last one lets go (a script
//! that showed its own camera for a moment and ends, or turns it off), the script camera director
//! stops showing script cameras, a mod's included. While [`set_keep`] is on, this detour of
//! `camBaseDirector::StopRendering` ([`g::CAM_DIRECTOR_STOP_RENDERING`]) ignores such requests for
//! the script director; the runtime's own [`crate::engine::cam_stop_rendering`] still goes
//! through. Other directors (cutscenes and so on) are never touched.
//!
//! [`uninstall`] points the function back at the game's own code (through the trampoline); a later
//! copy of the runtime finds it so and takes it over.

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[allow(unused_imports)]
use zrox_layout::game as g;

/// The game's own StopRendering (the moved prologue, then a jump back).
static TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
/// Whether requests from the game to stop showing script cameras are ignored.
static KEEP: AtomicBool = AtomicBool::new(false);
/// Set while the runtime itself stops them (always goes through).
static OURS: AtomicBool = AtomicBool::new(false);
/// How many stop requests were ignored (for the log).
static IGNORED: AtomicUsize = AtomicUsize::new(0);

/// The bytes moved to the trampoline: `push r15; push r14; push rsi; push rdi; push rbp; push rbx;
/// sub rsp, 0x28; test edx, edx` (whole instructions, none rip-relative).
#[allow(dead_code)]
const PROLOGUE: usize = 14;

/// Turns ignoring the game's stop requests on or off (installs the detour the first time).
pub fn set_keep(on: bool) -> Result<(), alloc::string::String> {
    if on && TRAMPOLINE.load(Ordering::Acquire) == 0 {
        // SAFETY: called from the runtime's hook in a verified game.
        unsafe { imp::install()? };
    }
    KEEP.store(on, Ordering::Release);
    Ok(())
}

/// How many times the game's stop requests were ignored so far.
pub fn ignored() -> usize {
    IGNORED.load(Ordering::Relaxed)
}

/// Runs `f` (a stop request of the runtime's own) so the detour lets it through.
pub fn ours<R>(f: impl FnOnce() -> R) -> R {
    OURS.store(true, Ordering::Release);
    let r = f();
    OURS.store(false, Ordering::Release);
    r
}

extern "C" fn hooked(dir: usize, blend_ms: u32, flag: u8) {
    if KEEP.load(Ordering::Acquire) && !OURS.load(Ordering::Acquire) && dir != 0 && dir == crate::engine::cam_director() {
        IGNORED.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let t = TRAMPOLINE.load(Ordering::Acquire);
    // SAFETY: the trampoline runs the game's own function.
    let original: extern "C" fn(usize, u32, u8) = unsafe { core::mem::transmute(t) };
    original(dir, blend_ms, flag);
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
        &g::CAM_DIRECTOR_STOP_RENDERING.bytes[..PROLOGUE]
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

    /// Detours StopRendering, or takes over the detour a copy loaded before left behind.
    ///
    /// # Safety
    /// Inside the hook, in a verified game.
    pub unsafe fn install() -> Result<(), String> {
        let base = crate::hooks::game_base();
        if base == 0 {
            return Err(String::from("not linked"));
        }
        let entry = base + g::CAM_DIRECTOR_STOP_RENDERING.rva as usize;
        let head = core::slice::from_raw_parts(entry as *const u8, PROLOGUE);
        if head == prologue() {
            let t = crate::hooks::detour_prologue(
                base,
                crate::hooks::game_size(),
                g::CAM_DIRECTOR_STOP_RENDERING.rva,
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
        KEEP.store(false, Ordering::Release);
        let t = TRAMPOLINE.load(Ordering::Acquire);
        let base = crate::hooks::game_base();
        if t != 0 && base != 0 {
            let entry = base + g::CAM_DIRECTOR_STOP_RENDERING.rva as usize;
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
        let _ = super::hooked as extern "C" fn(usize, u32, u8);
        Err(String::from("no game on this platform"))
    }

    pub fn uninstall() {
        super::KEEP.store(false, core::sync::atomic::Ordering::Release);
    }
}

pub use imp::uninstall;
