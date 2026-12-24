//! The game's asynchronous ped factory. It builds the model's default appearance as part of
//! creation. The synchronous factory used for vehicle occupants can leave standalone peds bare.

use crate::command::{self, Args, Handle};
use crate::link::{game_addr, game_base};
use crate::math::Vec3;
use crate::sys;
use core::sync::atomic::{AtomicUsize, Ordering};
use zrox_layout::game as g;

const TASK_TYPE: u64 = 0x50C4_00F3_3D4A_0D55;
const TLS_HEAP: usize = 0x1470;
const HEAP_HANDLES: usize = 0x1610;
const HEAP_HANDLE_COUNT: usize = 0x1618;
const HEAP_HANDLE_STRIDE: usize = 0x161C;
const TASK_FINISHED: u8 = 5;
const TLS_SLOTS: usize = 128;
static SCRIPT_TLS_SLOT: AtomicUsize = AtomicUsize::new(0);

fn readable(at: usize, size: usize) -> bool {
    let Some(end) = at.checked_add(size).filter(|_| at >= 0x10000) else { return false };
    let mut cursor = at;
    while cursor < end {
        let Some(region) = sys::query(cursor).filter(|r| r.readable()) else { return false };
        let next = region.base.saturating_add(region.size);
        if next <= cursor {
            return false;
        }
        cursor = next;
    }
    true
}

fn read<T: Copy>(at: usize) -> Option<T> {
    readable(at, core::mem::size_of::<T>()).then(|| {
        // SAFETY: the caller is in a live game context and the memory range was checked.
        unsafe { core::ptr::read_unaligned(at as *const T) }
    })
}

fn tls_slots() -> usize {
    let slots: usize;
    // SAFETY: the Windows x64 TEB points at the static TLS array here.
    unsafe { core::arch::asm!("mov {}, gs:[0x58]", out(reg) slots, options(nostack, readonly, preserves_flags)) };
    slots
}

fn tls_block(slots: usize, index: usize) -> Option<usize> {
    read(slots.checked_add(index * 8)?)
}

fn image_code(ptr: usize) -> bool {
    let base = game_base();
    (base..base + g::SIZE_OF_IMAGE as usize).contains(&ptr)
        && sys::query(ptr).is_some_and(|r| r.executable())
}

fn program(tls: usize, owner: u32) -> Option<usize> {
    let context: usize = read(tls.checked_add(g::TLS_SCRIPT_CONTEXT)?)?;
    let thread: usize = read(context.checked_add(g::script_thread::CONTEXT_THREAD)?)?;
    if read::<u32>(thread.checked_add(g::script_thread::ID)?)? != owner {
        return None;
    }
    let vtable: usize = read(context)?;
    let get: usize = read(vtable.checked_add(0x20)?)?;
    if !image_code(get) {
        return None;
    }
    // SAFETY: the function is the current live script context's program accessor.
    let get: extern "C" fn(usize) -> usize = unsafe { core::mem::transmute(get) };
    Some(get(context))
}

fn ped_task_type(program: usize) -> Option<u32> {
    let count: u32 = read(program.checked_add(g::script_thread::PROGRAM_IMPORT_COUNT)?)?;
    let table: usize = read(program.checked_add(g::script_thread::PROGRAM_IMPORTS)?)?;
    if count == 0 || count > 1_000 {
        return None;
    }
    for i in 0..count as usize {
        let Some((library, range)) = type_library(table.checked_add(i * 24)?) else { continue };
        for at in (range.start..range.end).step_by(1024) {
            let end = at.saturating_add(1024).min(range.end);
            let start = library.checked_add((at - range.start) as usize * 136)?;
            if !readable(start, (end - at) as usize * 136) {
                continue;
            }
            for (n, id) in (at..end).enumerate() {
                let id_at = start + n * 136 + 0x10;
                // SAFETY: the section of the type table containing the record was checked above.
                if unsafe { core::ptr::read_unaligned(id_at as *const u64) } == TASK_TYPE && id != 0 {
                    return Some(id);
                }
            }
        }
    }
    None
}

fn type_library(at: usize) -> Option<(usize, core::ops::Range<u32>)> {
    let owner: usize = read(at)?;
    let records: usize = read(owner.checked_add(0x30)?)?;
    let first = read::<u32>(at + 0x10)?;
    let end = read::<u32>(at + 0x14)?;
    let len = end.checked_sub(first)? as usize;
    (len > 0 && len <= 200_000 && records >= 0x10000).then_some((records, first..end))
}

#[repr(C, align(16))]
pub struct PedCreation {
    root: [u64; 4],
    heap: usize,
    tls_slot: usize,
}

pub enum Start {
    NoContext,
    NoTaskType,
    Refused,
    Pending(PedCreation),
}

impl PedCreation {
    /// Queue a dressed ped from inside a live game script context.
    ///
    /// # Safety
    /// The caller must hold the game's script lock or be executing in the script VM.
    pub unsafe fn start(owner: u32, model: u64, at: Vec3, heading: f32) -> Start {
        let slots = tls_slots();
        let preferred = SCRIPT_TLS_SLOT.load(Ordering::Relaxed);
        let chosen = core::iter::once(preferred).chain((0..TLS_SLOTS).filter(|&slot| slot != preferred))
            .find_map(|slot| {
                let block = tls_block(slots, slot)?;
                let program = program(block, owner)?;
                let heap = read::<usize>(block.checked_add(TLS_HEAP)?)?;
                readable(heap.checked_add(HEAP_HANDLES)?, 16).then_some((slot, program, heap))
            });
        let Some((tls_slot, program, heap)) = chosen else { return Start::NoContext };
        SCRIPT_TLS_SLOT.store(tls_slot, Ordering::Relaxed);
        let Some(token) = ped_task_type(program) else { return Start::NoTaskType };
        let mut args = Args::new();
        args.u64(model).vec3(at).f32(heading).bool(true).bool(false).bool(true);
        args.u32(0).u64(0).i32(-15_793_149).bool(true).u64(0).u64(0).u32(token);
        // SAFETY: the factory's 14 argument cells and reflected result type were checked.
        let task = unsafe { command::call(&g::CREATE_PED_ASYNC, &args, 1) }.u64() as usize;
        if !readable(task, 0x40) {
            return Start::Refused;
        }
        let mut job = Self { root: [0; 4], heap, tls_slot };
        // SAFETY: task is the live managed result and the script context has its heap.
        let root: extern "C" fn(*mut u64, usize) =
            unsafe { core::mem::transmute(game_addr(g::SCRIPT_TASK_ROOT.rva)) };
        root(job.root.as_mut_ptr(), task);
        if job.root[0] as u32 == 0 { Start::Refused } else { Start::Pending(job) }
    }

    /// Returns the completed entity handle, or an empty handle on refusal. A running task
    /// remains rooted. The collector can move it between frames.
    ///
    /// # Safety
    /// The same script heap must be active. Call under the script lock or in the script VM.
    pub unsafe fn poll(&mut self) -> Option<Handle> {
        let heap = read::<usize>(tls_block(tls_slots(), self.tls_slot)?.checked_add(TLS_HEAP)?)?;
        if heap != self.heap {
            return None;
        }
        let handles = read::<usize>(heap + HEAP_HANDLES)?;
        let count = read::<u32>(heap + HEAP_HANDLE_COUNT)?;
        let stride = read::<u32>(heap + HEAP_HANDLE_STRIDE)? as usize;
        let index = ((self.root[0] as u32) >> 4) & 0x00FF_FFFF;
        if index >= count || !(8..=256).contains(&stride) {
            return None;
        }
        let entry = read::<u64>(handles + index as usize * stride)?;
        let task = (entry & 0x00FF_FFFF_FFFF_FFFF) as usize;
        let words = read::<[u64; 7]>(task)?;
        if ((words[2] >> 16) as u8) < TASK_FINISHED {
            return None;
        }
        let handle = if ((words[2] >> 16) as u8) == TASK_FINISHED && words[4] == 0 {
            Handle([words[5], words[6]])
        } else {
            Handle::NONE
        };
        // SAFETY: the task has completed on the same game heap.
        let unroot: extern "C" fn(*mut u64, usize) =
            unsafe { core::mem::transmute(game_addr(g::SCRIPT_TASK_UNROOT.rva)) };
        unroot(self.root.as_mut_ptr(), 0);
        Some(handle)
    }
}
