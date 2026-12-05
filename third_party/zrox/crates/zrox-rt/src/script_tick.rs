//! Running inside the game's scripts, the way a script hook does.
//!
//! The game's script commands expect to be called by a running script: some read the running
//! script's state (they crash otherwise), and what they create belongs to it. The runtime's own
//! hook (the cheat-input handler) runs outside any script. So the runtime also detours one script
//! command every script calls all the time, PLAYER_PED_ID ([`g::SCRIPT_TICK_NATIVE`]): when a
//! script calls it, the runtime's tick runs first, inside that script, and the command then runs
//! unchanged.
//!
//! One script is followed (the first seen calling, while it keeps calling), and the tick runs at
//! most once every [`MIN_INTERVAL_MS`]. A re-entrant call (the tick itself calling the command)
//! goes straight to the game's code. [`uninstall`] points the command back at the game's own code
//! (the detour's trampoline); a later copy of the runtime finds it so and takes it over.

use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

#[allow(unused_imports)]
use zrox_layout::game as g;

use crate::sys;

/// The least time between two ticks (a script may call the command several times a frame).
pub const MIN_INTERVAL_MS: u64 = 4;
/// How long the followed script may go without calling before another one is followed.
pub const ANCHOR_STALE_MS: u64 = 1000;

/// The game code that runs the command as the game wrote it (the moved prologue, then a jump back).
static TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
/// The tick, an `fn()` as `usize` (0: none).
static TICK: AtomicUsize = AtomicUsize::new(0);
/// The OS thread running the tick now (0: none).
static INSIDE: AtomicU32 = AtomicU32::new(0);
/// The followed script's id, and when it last called.
static ANCHOR: AtomicU32 = AtomicU32::new(0);
static ANCHOR_SEEN: AtomicU64 = AtomicU64::new(0);
static LAST_TICK: AtomicU64 = AtomicU64::new(0);

/// The command context's first fields: `{args*, ret*, argc}`. A negative `argc` is the game asking
/// the command for its hash (no script is running it).
#[repr(C)]
struct Ctx {
    args: usize,
    ret: usize,
    argc: i32,
}

/// Whether the calling thread is inside the tick.
pub fn in_tick() -> bool {
    let me = sys::thread_id();
    me != 0 && INSIDE.load(Ordering::Acquire) == me
}

/// Whether ticks are coming (a script called recently).
pub fn active(now: u64) -> bool {
    TICK.load(Ordering::Acquire) != 0 && now.saturating_sub(ANCHOR_SEEN.load(Ordering::Acquire)) < ANCHOR_STALE_MS
}

/// The id of the script the ticks run in (0: none yet).
pub fn anchor() -> u32 {
    ANCHOR.load(Ordering::Acquire)
}

fn maybe_tick() {
    let tick = TICK.load(Ordering::Acquire);
    if tick == 0 {
        return;
    }
    let me = sys::thread_id();
    if me == 0 || INSIDE.load(Ordering::Acquire) == me {
        return; // the tick's own call
    }
    // SAFETY: inside a script command, in a verified game.
    let Some(id) = (unsafe { crate::script::current() }) else { return };
    let now = sys::now_ms();
    let anchor = ANCHOR.load(Ordering::Acquire);
    if anchor != id {
        if anchor != 0 && now.saturating_sub(ANCHOR_SEEN.load(Ordering::Acquire)) < ANCHOR_STALE_MS {
            return; // another script is followed
        }
        ANCHOR.store(id, Ordering::Release);
    }
    ANCHOR_SEEN.store(now, Ordering::Release);
    if now.saturating_sub(LAST_TICK.load(Ordering::Acquire)) < MIN_INTERVAL_MS {
        return;
    }
    if INSIDE.compare_exchange(0, me, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return; // the tick runs on another thread now
    }
    LAST_TICK.store(now, Ordering::Release);
    // SAFETY: only `install` stores here, an `fn()`.
    let f: fn() = unsafe { core::mem::transmute(tick) };
    f();
    INSIDE.store(0, Ordering::Release);
}

extern "C" fn hooked(ctx: *mut Ctx) {
    // SAFETY: the game passes its command context.
    if !ctx.is_null() && unsafe { (*ctx).argc } >= 0 {
        maybe_tick();
    }
    let t = TRAMPOLINE.load(Ordering::Acquire);
    // SAFETY: the trampoline runs the game's own command code.
    let original: extern "C" fn(*mut Ctx) = unsafe { core::mem::transmute(t) };
    original(ctx);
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
        &g::SCRIPT_TICK_NATIVE.bytes[..g::SCRIPT_TICK_PROLOGUE]
    }

    /// Writes the 8-byte jump target at the command's entry (one aligned-enough store within a
    /// cache line, so a thread entering at the same time sees the old or the new target).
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

    /// Whether `t` is a trampoline for this command: the moved prologue, then a jump to the rest.
    unsafe fn is_trampoline(t: usize, entry: usize) -> bool {
        let need = g::SCRIPT_TICK_PROLOGUE + RELAY.len() + 8;
        if t == 0 || !crate::sys::query(t).is_some_and(|r| r.readable() && r.base.saturating_add(r.size) >= t + need) {
            return false;
        }
        let p = prologue();
        let moved = core::slice::from_raw_parts(t as *const u8, p.len());
        let jmp = core::slice::from_raw_parts((t + p.len()) as *const u8, RELAY.len());
        let back = core::ptr::read_unaligned((t + p.len() + TARGET_AT) as *const u64) as usize;
        moved == p && jmp == RELAY && back == entry + p.len()
    }

    /// Detours the command so `tick` runs inside a running script. A copy loaded before (and
    /// stopped with [`uninstall`]) left the entry pointing at its trampoline: that one is reused.
    ///
    /// # Safety
    /// Inside the hook, in a verified game; `tick` must stay valid while the game runs.
    pub unsafe fn install(tick: fn()) -> Result<&'static str, String> {
        let base = crate::hooks::game_base();
        if base == 0 {
            return Err(String::from("not linked"));
        }
        let entry = base + g::SCRIPT_TICK_NATIVE.rva as usize;
        let head = core::slice::from_raw_parts(entry as *const u8, g::SCRIPT_TICK_PROLOGUE);
        if head == prologue() {
            let t = crate::hooks::detour_prologue(
                base,
                crate::hooks::game_size(),
                g::SCRIPT_TICK_NATIVE.rva,
                prologue(),
                hooked as *const c_void,
                Some(&TRAMPOLINE),
            )?;
            if t.is_none() {
                return Err(String::from("the command was changed by someone else"));
            }
            TICK.store(tick as usize, Ordering::Release);
            return Ok("installed");
        }
        if head[..RELAY.len()] == RELAY {
            let current = core::ptr::read_unaligned((entry + TARGET_AT) as *const u64) as usize;
            if is_trampoline(current, entry) {
                TRAMPOLINE.store(current, Ordering::Release);
                TICK.store(tick as usize, Ordering::Release);
                set_entry_target(entry, hooked as usize)?;
                return Ok("taken over from a copy loaded before");
            }
            return Err(format!("the command already jumps to {current:#x}, not a trampoline of ours"));
        }
        Err(String::from("the command's code isn't what this build has"))
    }

    /// Points the command back at the game's own code (through the trampoline) and stops ticking.
    pub fn uninstall() {
        TICK.store(0, Ordering::Release);
        let t = TRAMPOLINE.load(Ordering::Acquire);
        let base = crate::hooks::game_base();
        if t != 0 && base != 0 {
            let entry = base + g::SCRIPT_TICK_NATIVE.rva as usize;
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
    pub unsafe fn install(_tick: fn()) -> Result<&'static str, String> {
        let _ = super::hooked as extern "C" fn(*mut super::Ctx);
        Err(String::from("no game on this platform"))
    }

    pub fn uninstall() {
        super::TICK.store(0, core::sync::atomic::Ordering::Release);
    }
}

pub use imp::{install, uninstall};
