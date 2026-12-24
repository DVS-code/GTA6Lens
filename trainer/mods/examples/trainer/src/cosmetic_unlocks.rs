use alloc::format;
use core::sync::atomic::{AtomicBool, Ordering};
use zrox::{Error, Flow, Game, Result, stats};
use zrox::__private::rt::{engine, layout::game as sites, link, sys};

const TABLE: &[u8] = include_bytes!("cosmetic-unlocks.bin");
const ROW_BYTES: usize = 6;
const BATCH: usize = 80;
const NON_SAVEABLE: u8 = 0x80;
static ACTIVE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
struct Grant {
    hash: u32,
    flags: u8,
}

impl Grant {
    fn read(row: &[u8]) -> Self {
        Self { hash: u32::from_le_bytes(row[..4].try_into().unwrap()), flags: row[4] }
    }

    fn wanted(self, current: u8) -> Option<u8> {
        if current & NON_SAVEABLE != 0 || current & self.flags == self.flags {
            return None;
        }
        Some(current | self.flags)
    }
}

#[repr(C)]
struct AwardEntry {
    hash: u32,
    flags: u8,
    reserved: [u8; 7],
}

fn manager() -> Option<usize> {
    // Displacement of the RIP-relative manager load in the registered unlock query.
    let pointer = link::game_addr(sites::STORY_UNLOCK_MANAGER_READ.rva + 7 + 0x0942_2bf3);
    let manager: usize = unsafe { engine::rd(pointer) };
    if !engine::plausible(manager) || !sys::query(manager).is_some_and(|region| {
        region.writable() && manager + 0x49 <= region.base.saturating_add(region.size)
    }) {
        return None;
    }
    // The native query uses fallback defaults when this table hasn't been initialized.
    let capacity: u32 = unsafe { engine::rd(manager) };
    let count: u32 = unsafe { engine::rd(manager + 4) };
    let table: usize = unsafe { engine::rd(manager + 8) };
    (capacity.is_power_of_two() && count > 0 && count <= capacity && engine::plausible(table))
        .then_some(manager)
}

fn state(manager: usize, hash: u32) -> Option<u8> {
    let read: extern "C" fn(usize, u32) -> usize =
        unsafe { core::mem::transmute(link::game_addr(sites::STORY_UNLOCK_STATE.rva)) };
    let entry = read(manager, hash);
    engine::plausible(entry).then(|| unsafe { engine::rd(entry) })
}

enum Outcome {
    Unchanged,
    Applied,
    Refused,
}

fn apply(manager: usize, grant: Grant) -> Outcome {
    let current = state(manager, grant.hash).unwrap_or(0);
    if current & grant.flags == grant.flags {
        return Outcome::Unchanged;
    }
    if current & NON_SAVEABLE != 0 {
        return Outcome::Refused;
    }
    let Some(flags) = grant.wanted(current) else { return Outcome::Unchanged };
    let award = AwardEntry { hash: grant.hash, flags, reserved: [0; 7] };
    let apply_award: extern "C" fn(usize, *const AwardEntry, u32) =
        unsafe { core::mem::transmute(link::game_addr(sites::STORY_UNLOCK_AWARD.rva)) };
    // This existing award context suppresses per-item "new" notifications. The award routine
    // still inserts or updates the persistent unlock entry and invokes its change callbacks.
    apply_award(manager, &award, 0x611b_9654);
    if state(manager, grant.hash).is_some_and(|saved| saved & flags == flags && saved & NON_SAVEABLE == 0) {
        Outcome::Applied
    } else {
        Outcome::Refused
    }
}

struct Running;

impl Drop for Running {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::Release);
    }
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

pub fn unlock(g: &Game<'_>) -> Result<()> {
    let _ = g.player()?;
    if stats::is_saving(g) {
        return Err(Error::Refused("wait for the story save to finish"));
    }
    let active_manager = manager().ok_or(Error::Refused("the story unlock catalog is still loading"))?;
    ACTIVE.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .map_err(|_| Error::Refused("cosmetic unlocks are already being applied"))?;
    let running = Running;
    let mut batches = TABLE.chunks(BATCH * ROW_BYTES);
    let mut applied = 0;
    let mut refused = 0;
    crate::say(g, "Applying player, vehicle, and weapon cosmetic unlocks");
    g.every(16, move |g| {
        let _guard = &running;
        if manager() != Some(active_manager) || g.player().is_err() {
            crate::say(g, "The story session changed. Open Unlock All again after loading.");
            return Ok(Flow::Stop);
        }
        if stats::is_saving(g) {
            return Ok(Flow::Continue);
        }
        if let Some(batch) = batches.next() {
            for row in batch.chunks_exact(ROW_BYTES) {
                match apply(active_manager, Grant::read(row)) {
                    Outcome::Applied => applied += 1,
                    Outcome::Refused => refused += 1,
                    Outcome::Unchanged => {}
                }
            }
            return Ok(Flow::Continue);
        }
        let save = if applied != 0 && stats::autosave(g).is_ok() {
            "Story autosave requested."
        } else if applied != 0 {
            "Save your story to keep these unlocks."
        } else {
            ""
        };
        let summary = if refused == 0 {
            format!("{applied} new cosmetic unlocks. {save}")
        } else {
            format!("{applied} new unlocks. {refused} entries refused. {save}")
        };
        crate::say(g, summary.trim_end());
        Ok(Flow::Stop)
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_preserves_other_flags_and_skips_non_saveable_entries() {
        let grant = Grant { hash: 1, flags: 14 };
        assert_eq!(grant.wanted(0), Some(14));
        assert_eq!(grant.wanted(0x11), Some(0x1f));
        assert_eq!(grant.wanted(0x1f), None);
        assert_eq!(grant.wanted(0x80), None);
    }

    #[test]
    fn contains_distinct_story_shop_categories_and_verified_underglow_items() {
        assert!(TABLE.len().is_multiple_of(ROW_BYTES));
        let mut counts = [0; 3];
        let mut before = 0;
        for row in TABLE.chunks_exact(ROW_BYTES) {
            let grant = Grant::read(row);
            assert!(grant.hash > before);
            assert!(grant.flags & 2 != 0 && grant.flags & !14 == 0);
            counts[usize::from(row[5]) - 1] += 1;
            before = grant.hash;
        }
        assert!(counts[0] > 1_000 && counts[1] > 10_000 && counts[2] > 1_000);
        for hash in [0x8b16_ff0d, 0xf0f9_dc27, 0x2aeb_c2ed, 0x58cb_417a, 0xb688_940e] {
            assert!(TABLE.chunks_exact(ROW_BYTES).any(|row| Grant::read(row).hash == hash && row[5] == 2));
        }
    }
}
