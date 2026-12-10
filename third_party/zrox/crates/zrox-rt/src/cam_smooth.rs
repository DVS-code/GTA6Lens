//! Frame-smooth camera offsets.
//!
//! Mods update their cameras from the hook, which runs fewer times a second than the game draws
//! frames (about 20 against 30 here), so a camera whose offsets change at every update moves in
//! steps: some frames it moves, some it doesn't. [`glide`] hands the new offsets to a hook on the
//! game's camera update (it runs once a frame, right after the cameras are worked out; Menyoo DX12
//! hooks the same call): each frame it eases the camera from where it was towards the new offsets,
//! over the time between two updates, so it moves a little every frame.
//!
//! The hook redirects one `call` in the frame's camera step ([`g::CAM_FRAME_CALL`] to
//! [`g::CAM_FRAME_UPDATE`]) through a relay to [`hooked`], which calls the game's function first.
//! [`uninstall`] puts the game's own call back; a later copy of the runtime does the same before
//! hooking it again.

use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};

#[allow(unused_imports)]
use zrox_layout::game as g;

/// The camera being eased (-1: none).
static HANDLE: AtomicI32 = AtomicI32::new(-1);
/// Its offsets (attach x, y, z, look x, y, z) when the latest update came, and the new ones.
static FROM: [AtomicU32; 6] = [const { AtomicU32::new(0) }; 6];
static TO: [AtomicU32; 6] = [const { AtomicU32::new(0) }; 6];
/// When the latest update came (µs), and the usual time between updates (µs).
static SET_US: AtomicU64 = AtomicU64::new(0);
static INTERVAL_US: AtomicU64 = AtomicU64::new(45_000);
/// Whether the hook is in.
static INSTALLED: AtomicBool = AtomicBool::new(false);
/// The hook could not go in: offsets are set at once instead.
static FAILED: AtomicBool = AtomicBool::new(false);
/// Frames the hook eased a camera on (for the log).
static FRAMES: AtomicU64 = AtomicU64::new(0);

fn load(a: &[AtomicU32; 6]) -> [f32; 6] {
    core::array::from_fn(|i| f32::from_bits(a[i].load(Ordering::Relaxed)))
}

fn store(a: &[AtomicU32; 6], v: [f32; 6]) {
    for (i, x) in v.iter().enumerate() {
        a[i].store(x.to_bits(), Ordering::Relaxed);
    }
}

/// Where the eased camera is at time `now` (µs).
fn at(now: u64) -> [f32; 6] {
    let (from, to) = (load(&FROM), load(&TO));
    let span = INTERVAL_US.load(Ordering::Relaxed).max(1) as f32;
    let t = ((now.saturating_sub(SET_US.load(Ordering::Relaxed))) as f32 / span).clamp(0.0, 1.0);
    core::array::from_fn(|i| from[i] + (to[i] - from[i]) * t)
}

/// Moves camera `handle`'s ride and look offsets to `attach` / `look`, eased frame by frame over
/// the time until the next update. Falls back to setting them at once if the frame hook can't go
/// in. `false` if the camera is gone or rides on nothing.
pub fn glide(handle: i32, attach: [f32; 3], look: [f32; 3]) -> bool {
    let new = [attach[0], attach[1], attach[2], look[0], look[1], look[2]];
    if !INSTALLED.load(Ordering::Acquire) && !FAILED.load(Ordering::Relaxed) {
        // SAFETY: called from the runtime's hook in a verified game.
        match unsafe { imp::install() } {
            Ok(()) => {
                INSTALLED.store(true, Ordering::Release);
                crate::log!("camera: eased frame by frame (frame hook in)");
            }
            Err(e) => {
                FAILED.store(true, Ordering::Relaxed);
                crate::log!("camera: no frame hook ({e}); offsets change at each update");
            }
        }
    }
    if !INSTALLED.load(Ordering::Acquire) {
        return crate::engine::cam_set_offsets_quietly(handle, attach, look);
    }
    let now = crate::sys::now_us();
    if HANDLE.load(Ordering::Acquire) == handle {
        // The time between updates, smoothed (so one slow update doesn't stretch the next).
        let dt = now.saturating_sub(SET_US.load(Ordering::Relaxed));
        if (5_000..250_000).contains(&dt) {
            let old = INTERVAL_US.load(Ordering::Relaxed);
            INTERVAL_US.store((old * 3 + dt) / 4, Ordering::Relaxed);
        }
        store(&FROM, at(now));
    } else {
        // A new camera starts where it is told.
        if !crate::engine::cam_set_offsets_quietly(handle, attach, look) {
            return false;
        }
        store(&FROM, new);
    }
    store(&TO, new);
    SET_US.store(now, Ordering::Relaxed);
    HANDLE.store(handle, Ordering::Release);
    true
}

/// Stops easing (the camera is gone, or something else moves it now).
pub fn stop() {
    HANDLE.store(-1, Ordering::Release);
}

/// How many frames the hook eased a camera on.
pub fn frames() -> u64 {
    FRAMES.load(Ordering::Relaxed)
}

/// Runs once a frame in place of the game's camera call.
#[allow(dead_code)]
extern "C" fn hooked() {
    let f = crate::link::game_addr(g::CAM_FRAME_UPDATE.rva);
    // SAFETY: the game's own function, which the redirected call went to (no arguments).
    unsafe { core::mem::transmute::<usize, extern "C" fn()>(f)() };
    let h = HANDLE.load(Ordering::Acquire);
    if h < 0 {
        return;
    }
    let v = at(crate::sys::now_us());
    if crate::engine::cam_set_offsets_quietly(h, [v[0], v[1], v[2]], [v[3], v[4], v[5]]) {
        FRAMES.fetch_add(1, Ordering::Relaxed);
    } else {
        HANDLE.store(-1, Ordering::Release);
    }
}

/// Puts the game's own call back (at unload).
pub fn uninstall() {
    stop();
    if INSTALLED.swap(false, Ordering::AcqRel) {
        // SAFETY: restores the game's own bytes at a verified site.
        unsafe { imp::restore() };
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod imp {
    use alloc::string::String;
    use core::ffi::c_void;

    use super::*;
    use crate::hooks::{self, CallSite, HookStatus};

    /// The game's own `call rel32` at the site.
    fn original_bytes(base: usize) -> [u8; 5] {
        let from = base + g::CAM_FRAME_CALL as usize;
        let rel = (base as i64 + g::CAM_FRAME_UPDATE.rva as i64) - (from as i64 + 5);
        let r = (rel as i32).to_le_bytes();
        [0xE8, r[0], r[1], r[2], r[3]]
    }

    pub unsafe fn restore() {
        let base = hooks::game_base();
        let Some(api) = crate::win32::api() else { return };
        if base == 0 {
            return;
        }
        let from = base + g::CAM_FRAME_CALL as usize;
        let bytes = original_bytes(base);
        let mut old = 0u32;
        if (api.virtual_protect)(from as *const c_void, 5, 0x40, &mut old) == 0 {
            return;
        }
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), from as *mut u8, 5);
        let mut unused = 0u32;
        (api.virtual_protect)(from as *const c_void, 5, old, &mut unused);
        (api.flush_instruction_cache)((api.get_current_process)(), from as *const c_void, 5);
    }

    pub unsafe fn install() -> Result<(), String> {
        let base = hooks::game_base();
        if base == 0 {
            return Err(String::from("no game image"));
        }
        let size = hooks::game_size();
        let from = base + g::CAM_FRAME_CALL as usize;
        let here = core::slice::from_raw_parts(from as *const u8, 5);
        if here[0] != 0xE8 {
            return Err(String::from("the camera call isn't a call"));
        }
        if here != original_bytes(base) {
            // An earlier copy of the runtime (unloaded without putting it back) has it: take it.
            restore();
        }
        let call = CallSite { call_rva: g::CAM_FRAME_CALL, original_rva: g::CAM_FRAME_UPDATE.rva, replacement: hooked as *const c_void };
        match hooks::redirect_with_tail_jumps(base, size, &[call], &[])? {
            HookStatus::Installed => Ok(()),
            HookStatus::AlreadyPatched => Err(String::from("something else hooks the camera call")),
        }
    }
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
mod imp {
    pub unsafe fn install() -> Result<(), alloc::string::String> {
        Err(alloc::string::String::from("only on Windows"))
    }
    pub unsafe fn restore() {}
}
