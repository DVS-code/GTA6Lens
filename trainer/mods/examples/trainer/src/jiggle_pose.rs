//! Applies per-actor offsets to private copies of render poses. Animation and physics
//! retain the unmodified skeleton.

use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use zrox::__private::rt::{engine, hooks, layout::game as site, link, sys};
use zrox::{Entity, Error, Result, Vec3};

const HEADER_BYTES: usize = 0x1E0;
const STRIDE: usize = 48;
const TRANSLATION: usize = 16;
const TOTAL: usize = 0x1D4;
const ACTIVE: usize = 0x1D8;
const METADATA: usize = 0x18;
const MAX_BONES: usize = 1536;
const POSE_BYTES: usize = 160 * 1024;

// Game skeleton tags. Look up their index independently for each rig and outfit.
const TAGS: [(&str, usize, f32); 14] = [
    ("BM_L_Breast", 0, 0.74),
    ("BM_L_Top_Breast", 0, 0.54),
    ("BM_L_Bot_Breast", 0, 0.88),
    ("SEC_L_Mid_Breast", 0, 0.97),
    ("SEC_L_Full_Breast", 0, 1.0),
    ("BM_R_Breast", 1, 0.74),
    ("BM_R_Top_Breast", 1, 0.54),
    ("BM_R_Bot_Breast", 1, 0.88),
    ("SEC_R_Mid_Breast", 1, 0.97),
    ("SEC_R_Full_Breast", 1, 1.0),
    ("BM_L_Butt", 2, 0.76),
    ("MH_L_Butt", 2, 1.0),
    ("BM_R_Butt", 3, 0.76),
    ("MH_R_Butt", 3, 1.0),
];
const NO_BONE: u16 = u16::MAX;

#[derive(Clone, Copy)]
struct Rig {
    address: usize,
    parent: usize,
    definition: usize,
    count: u32,
    bones: [u16; TAGS.len()],
}

impl Rig {
    const EMPTY: Self = Self {
        address: 0,
        parent: 0,
        definition: 0,
        count: 0,
        bones: [NO_BONE; TAGS.len()],
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Actor {
    pub address: usize,
    slot: u32,
    archetype: usize,
}

impl Actor {
    pub fn from_entity(entity: Entity<'_>) -> Option<Self> {
        entity.is_alive().then(|| Self {
            address: entity.address(),
            slot: entity.slot(),
            archetype: unsafe { engine::rd(entity.address() + site::entity::ARCHETYPE) },
        })
    }

    pub fn is_live(self) -> bool {
        engine::Pool::Peds.slot_of(self.address) == Some(self.slot)
            && unsafe { engine::rd::<usize>(self.address + site::entity::ARCHETYPE) } == self.archetype
    }

    pub fn position(self) -> Option<Vec3> {
        // SAFETY: the pool slot and archetype still refer to this actor.
        self.is_live().then(|| unsafe { engine::position(self.address) })
    }

    fn matrix(self) -> usize {
        self.address + site::entity::RIGHT
    }

    pub fn is_female_human(self) -> bool {
        const BODY_KIND: usize = 0x264;
        const HUMAN_BODY: u32 = 0xf6a7_0676;
        const SEX_FLAGS: usize = 0x2b;
        if !self.is_live() || !readable(self.archetype, BODY_KIND + 4) {
            return false;
        }
        unsafe {
            let body = engine::rd::<u32>(self.archetype + BODY_KIND);
            if body != 0 && body != HUMAN_BODY {
                return false;
            }
            let component: extern "C" fn(u32) -> usize =
                core::mem::transmute(link::game_addr(site::PED_SEX_COMPONENT.rva));
            let info = component(engine::rd(self.address + site::entity::ID));
            readable(info, SEX_FLAGS + 1) && engine::rd::<u8>(info + SEX_FLAGS) & 8 == 0
        }
    }
}

#[derive(Clone, Copy)]
pub struct Rigs {
    rigs: [Rig; 3],
    pub counts: [usize; 2],
}

impl Default for Rigs {
    fn default() -> Self {
        Self { rigs: [Rig::EMPTY; 3], counts: [0; 2] }
    }
}

impl Rigs {
    /// Samples unmodified translations from the animation pose, in the actor's local space.
    pub fn animation_sample(self, groups: [bool; 2], regions: &mut SampleRegions) -> [Option<Vec3>; 4] {
        [self.rigs[1], self.rigs[0], self.rigs[2]].into_iter()
            .find_map(|rig| sample_rig(rig, groups, regions))
            .unwrap_or([None; 4])
    }
}

/// Reuse address bounds across a single simulation update. Larp can remap title memory
/// between updates, so the cache never survives the callback.
#[derive(Default)]
pub struct SampleRegions {
    regions: [Option<sys::Region>; 8],
    next: usize,
}

impl SampleRegions {
    fn readable(&mut self, start: usize, bytes: usize) -> bool {
        let Some(end) = start.checked_add(bytes).filter(|_| engine::plausible(start)) else {
            return false;
        };
        let covers = |region: &sys::Region| {
            start >= region.base && end <= region.base.saturating_add(region.size)
        };
        if let Some(region) = self.regions.iter().flatten().find(|region| covers(region)) {
            return region.readable();
        }
        let region = sys::query(start);
        self.regions[self.next] = region;
        self.next = (self.next + 1) % self.regions.len();
        region.is_some_and(|r| r.readable() && covers(&r))
    }
}

fn sample_rig(rig: Rig, groups: [bool; 2], regions: &mut SampleRegions) -> Option<[Option<Vec3>; 4]> {
    if rig.definition == 0
        || !rig.bones.iter().zip(&TAGS).any(|(&bone, &(_, side, _))| bone != NO_BONE && groups[side / 2])
        || !regions.readable(rig.address, HEADER_BYTES) {
        return None;
    }
    // SAFETY: the header, pose bounds, and each mapped bone are checked before use.
    unsafe {
        if engine::rd::<u32>(rig.address + TOTAL) != rig.count
            || engine::rd::<usize>(rig.address + METADATA) != rig.definition {
            return None;
        }
        let count = rig.count as usize;
        let active = engine::rd::<u32>(rig.address + ACTIVE) as usize;
        let source = engine::rd::<usize>(rig.address);
        let remap_at = STRIDE * (2 * active.min(MAX_BONES) + 1);
        if active == 0 || active > MAX_BONES || !regions.readable(source, remap_at + count * 4) {
            return None;
        }
        let mut sample = [None; 4];
        for (&bone, &(_, side, _)) in rig.bones.iter().zip(&TAGS) {
            if !groups[side / 2] || sample[side].is_some() || bone as usize >= count {
                continue;
            }
            let mapped = engine::rd::<i16>(source + remap_at + bone as usize * 2) as u16 as usize;
            if mapped >= active {
                continue;
            }
            let at = source + STRIDE * (active + 1 + mapped) + TRANSLATION;
            let point = Vec3::new(engine::rd(at), engine::rd(at + 4), engine::rd(at + 8));
            if point.is_finite() {
                sample[side] = Some(point);
            }
        }
        sample.iter().any(Option::is_some).then_some(sample)
    }
}

#[derive(Clone, Copy)]
pub struct DrawPose {
    actor: Actor,
    rigs: Rigs,
    offsets: [Vec3; 4],
}

impl DrawPose {
    pub fn new(actor: Actor, rigs: Rigs, offsets: [Vec3; 4]) -> Option<Self> {
        (rigs.counts != [0; 2] && offsets.iter().any(|offset| offset.dot(*offset) >= 0.000_000_04))
            .then_some(Self { actor, rigs, offsets })
    }

    fn find(&self, key: DrawKey) -> Option<Rig> {
        self.rigs.rigs.iter().copied().find(|rig| {
            rig.definition != 0 && rig.definition == key.definition && rig.count == key.count
                && (self.actor.matrix() == key.parent || (rig.address == key.input && rig.parent == key.parent))
        })
    }
}

#[derive(Clone, Copy)]
struct DrawKey {
    input: usize,
    parent: usize,
    definition: usize,
    count: u32,
}

#[derive(Default)]
pub struct NpcFrame {
    actors: Vec<DrawPose>,
    direct: Vec<(usize, usize)>,
}

impl NpcFrame {
    pub fn clear(&mut self) {
        self.actors.clear();
        self.direct.clear();
    }

    pub fn push(&mut self, pose: DrawPose) {
        self.actors.push(pose);
    }

    fn index(&mut self) {
        self.actors.sort_unstable_by_key(|pose| pose.actor.address);
        for (i, target) in self.actors.iter().enumerate() {
            for rig in target.rigs.rigs.iter().filter(|rig| rig.address != 0) {
                self.direct.push((rig.address, i));
            }
        }
        self.direct.sort_unstable();
        self.direct.dedup();
    }

    fn owner(&self, input: usize, parent: usize) -> Option<DrawPose> {
        if let Ok(i) = self.actors.binary_search_by_key(&parent, |target| target.actor.matrix()) {
            return Some(self.actors[i]);
        }
        let from = self.direct.partition_point(|&(address, _)| address < input);
        let to = self.direct.partition_point(|&(address, _)| address <= input);
        let [(_, i)] = self.direct[from..to] else {
            // A direct rig shared by multiple actors must have an unambiguous owner.
            return None;
        };
        Some(self.actors[i])
    }
}

struct Frame {
    player: Option<DrawPose>,
    npcs: NpcFrame,
}

struct FrameStore {
    busy: AtomicBool,
    value: UnsafeCell<Frame>,
}

// Readers copy a target while this flag is held. No engine calls or allocations occur inside
// the render critical section, and the palette workers never wait for the flag.
unsafe impl Sync for FrameStore {}

impl FrameStore {
    const fn new() -> Self {
        Self {
            busy: AtomicBool::new(false),
            value: UnsafeCell::new(Frame {
                player: None,
                npcs: NpcFrame { actors: Vec::new(), direct: Vec::new() },
            }),
        }
    }

    fn try_lock(&self) -> Option<FrameGuard<'_>> {
        self.busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok().map(|_| FrameGuard(self))
    }

    fn lock(&self) -> FrameGuard<'_> {
        loop {
            if let Some(frame) = self.try_lock() {
                return frame;
            }
            core::hint::spin_loop();
        }
    }
}

struct FrameGuard<'a>(&'a FrameStore);

impl Deref for FrameGuard<'_> {
    type Target = Frame;

    fn deref(&self) -> &Frame {
        // SAFETY: this guard exclusively owns the store until drop.
        unsafe { &*self.0.value.get() }
    }
}

impl DerefMut for FrameGuard<'_> {
    fn deref_mut(&mut self) -> &mut Frame {
        // SAFETY: this guard exclusively owns the store until drop.
        unsafe { &mut *self.0.value.get() }
    }
}

impl Drop for FrameGuard<'_> {
    fn drop(&mut self) {
        self.0.busy.store(false, Ordering::Release);
    }
}

static FRAME: FrameStore = FrameStore::new();

const FILTER_WORDS: usize = 16;
const FILTER_BITS: usize = FILTER_WORDS * usize::BITS as usize;
static NPC_FILTER: [AtomicUsize; FILTER_WORDS] = [const { AtomicUsize::new(0) }; FILTER_WORDS];

fn filter_bits(key: usize) -> [(usize, usize); 2] {
    let mixed = (key ^ (key >> 13)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    [mixed >> 30, mixed >> 52].map(|value| {
        let bit = value % FILTER_BITS;
        (bit / usize::BITS as usize, 1 << (bit % usize::BITS as usize))
    })
}

fn npc_filter(frame: &NpcFrame) -> [usize; FILTER_WORDS] {
    let mut filter = [0; FILTER_WORDS];
    for key in frame.actors.iter().map(|p| p.actor.matrix()).chain(frame.direct.iter().map(|&(key, _)| key)) {
        for (word, bit) in filter_bits(key) {
            filter[word] |= bit;
        }
    }
    filter
}

fn may_match_npc(input: usize, parent: usize) -> bool {
    [parent, input].into_iter().any(|key| {
        filter_bits(key).into_iter().all(|(word, bit)| NPC_FILTER[word].load(Ordering::Relaxed) & bit != 0)
    })
}

static PLAYER_ENABLED: AtomicBool = AtomicBool::new(false);
static NPC_ENABLED: AtomicBool = AtomicBool::new(false);
static ACTIVE_PLAYER: AtomicUsize = AtomicUsize::new(0);
static PLAYER_MATRIX: AtomicUsize = AtomicUsize::new(0);
static TARGETS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static PASSES: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static HOOKS: sys::Mutex<[Option<hooks::AlignedDetour>; 3]> = sys::Mutex::new([None, None, None]);
static ORIGINALS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

#[repr(align(16))]
struct Aligned<const N: usize>([u8; N]);

struct Scratch {
    busy: AtomicBool,
    header: UnsafeCell<Aligned<HEADER_BYTES>>,
    pose: UnsafeCell<Aligned<POSE_BYTES>>,
}

// The draw call holds the slot until it has finished using both buffers.
unsafe impl Sync for Scratch {}

impl Scratch {
    const fn new() -> Self {
        Self {
            busy: AtomicBool::new(false),
            header: UnsafeCell::new(Aligned([0; HEADER_BYTES])),
            pose: UnsafeCell::new(Aligned([0; POSE_BYTES])),
        }
    }
}

struct Slot(&'static Scratch);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.busy.store(false, Ordering::Release);
    }
}

static SCRATCH: [Scratch; 8] = [const { Scratch::new() }; 8];

fn readable(start: usize, bytes: usize) -> bool {
    start.checked_add(bytes).is_some_and(|end| {
        engine::plausible(start)
            && sys::query(start).is_some_and(|region| region.readable() && end <= region.base.saturating_add(region.size))
    })
}

pub fn passes(npc: bool) -> usize {
    PASSES[usize::from(npc)].load(Ordering::Relaxed)
}

pub fn set_active_player(player: Option<Actor>) {
    ACTIVE_PLAYER.store(player.map_or(0, |actor| actor.address), Ordering::Release);
}

pub fn publish_player(target: Option<DrawPose>) {
    if target.is_none() && !PLAYER_ENABLED.load(Ordering::Relaxed) {
        return;
    }
    FRAME.lock().player = target;
    PLAYER_MATRIX.store(target.map_or(0, |pose| pose.actor.matrix()), Ordering::Release);
    for (slot, i) in TARGETS.iter().zip(0..3) {
        slot.store(target.map_or(0, |pose| pose.rigs.rigs[i].address), Ordering::Release);
    }
    PLAYER_ENABLED.store(target.is_some(), Ordering::Release);
}

pub fn publish_npcs(next: &mut NpcFrame) {
    if next.actors.is_empty() && !NPC_ENABLED.load(Ordering::Relaxed) {
        return;
    }
    next.index();
    let enabled = !next.actors.is_empty();
    let filter = npc_filter(next);
    let mut frame = FRAME.lock();
    core::mem::swap(&mut frame.npcs, next);
    for (word, bits) in NPC_FILTER.iter().zip(filter) {
        word.store(bits, Ordering::Relaxed);
    }
    NPC_ENABLED.store(enabled, Ordering::Release);
}

pub fn clear_npcs() {
    NPC_ENABLED.store(false, Ordering::Release);
    FRAME.lock().npcs.clear();
}

pub fn clear() {
    publish_player(None);
    clear_npcs();
    set_active_player(None);
}

pub fn unload() {
    clear();
    for hook in HOOKS.lock().iter_mut().filter_map(Option::take) {
        if let Err(error) = hook.restore() {
            zrox::log!("jiggle: failed to restore render entry: {error}");
        }
    }
}

pub fn install() -> Result<()> {
    let mut hooks = HOOKS.lock();
    if hooks.iter().all(Option::is_some) {
        return Ok(());
    }
    let routes = [
        (site::JIGGLE_BUILD_PARAMS, build_from_params as *const c_void),
        (site::JIGGLE_BUILD_PALETTE, build_palette as *const c_void),
        (site::JIGGLE_ALLOC_PALETTE, allocate_palette as *const c_void),
    ];
    for (i, (route, detour)) in routes.into_iter().enumerate() {
        let bytes = route.bytes[..8].try_into().unwrap();
        match unsafe { hooks::detour_aligned_entry(route.rva, bytes, detour, &ORIGINALS[i]) } {
            Ok(hook) => hooks[i] = Some(hook),
            Err(error) => {
                zrox::log!("jiggle: {error}");
                for hook in hooks.iter_mut().filter_map(Option::take) {
                    let _ = hook.restore();
                }
                return Err(Error::Unsupported("the game or another mod changed the jiggle render path"));
            }
        }
    }
    Ok(())
}

unsafe fn identify_rig(address: usize, previous: &[Rig; 3]) -> Rig {
    if !readable(address, HEADER_BYTES) {
        return Rig::EMPTY;
    }
    let count = engine::rd::<u32>(address + TOTAL);
    if count == 0 || count as usize > MAX_BONES {
        return Rig::EMPTY;
    }
    let definition = engine::rd::<usize>(address + METADATA);
    let parent = engine::rd::<usize>(address + 8);
    if !readable(definition, 32) {
        return Rig::EMPTY;
    }
    let mut result = Rig {
        address,
        parent,
        definition,
        count,
        bones: [NO_BONE; TAGS.len()],
    };
    if let Some(cached) = previous.iter().find(|rig| rig.definition == definition && rig.count == count) {
        result.bones = cached.bones;
        return result;
    }
    let resolve: extern "C" fn(usize, u32, *mut i32) -> bool = core::mem::transmute(link::game_addr(site::JIGGLE_FIND_BONE.rva));
    for (bone, &(name, _, _)) in result.bones.iter_mut().zip(&TAGS) {
        let mut index = -1;
        if resolve(address, zrox::hash::joaat(name), &mut index) && (0..count as i32).contains(&index) {
            *bone = index as u16;
        }
    }
    result
}

pub fn identify(actor: Actor, previous: Rigs) -> Rigs {
    let ped = actor.address;
    if !actor.is_live() {
        return Rigs::default();
    }
    // The game has separate animation and draw rigs. Refresh after outfit and model changes.
    let rigs = unsafe {
        let get: extern "C" fn(usize) -> usize = core::mem::transmute(link::game_addr(site::JIGGLE_GET_PED_SKELETON.rva));
        let handler = engine::rd::<usize>(ped + 0xD8);
        let pick = |field: usize, inner: usize| {
            if !readable(handler, field + 8) {
                return 0;
            }
            let component = engine::rd::<usize>(handler + field);
            if !readable(component, inner + 8) {
                return 0;
            }
            engine::rd::<usize>(component + inner)
        };
        [
            identify_rig(pick(0x80, 0x40), &previous.rigs),
            identify_rig(get(ped), &previous.rigs),
            identify_rig(pick(0x10, 0x60), &previous.rigs),
        ]
    };
    let mut counts = [0; 2];
    for rig in rigs {
        let mut rig_counts = [0; 2];
        for (bone, (_, side, _)) in rig.bones.into_iter().zip(TAGS) {
            if bone != NO_BONE {
                rig_counts[side / 2] += 1;
            }
        }
        for i in 0..2 {
            counts[i] = counts[i].max(rig_counts[i]);
        }
    }
    Rigs { rigs, counts }
}

/// Host writes only a copied palette input. The original pose is retained even if the render
/// builder calls another detoured builder, and other game workers keep using their own poses.
unsafe fn copy_with_motion(input: usize) -> Option<(Slot, usize)> {
    let player_enabled = PLAYER_ENABLED.load(Ordering::Acquire);
    let npc_enabled = NPC_ENABLED.load(Ordering::Acquire);
    if !(player_enabled || npc_enabled) || !engine::plausible(input) {
        return None;
    }
    let parent = engine::rd::<usize>(input + 8);
    let may_be_player = player_enabled && (PLAYER_MATRIX.load(Ordering::Acquire) == parent
        || TARGETS.iter().any(|p| p.load(Ordering::Acquire) == input));
    let may_be_npc = npc_enabled && may_match_npc(input, parent);
    if !may_be_player && !may_be_npc {
        return None;
    }
    // A nested build with a private pose has already had its offsets applied.
    let scratch_start = SCRATCH.as_ptr() as usize;
    if (scratch_start..scratch_start + core::mem::size_of_val(&SCRATCH)).contains(&input) {
        return None;
    }
    let (target, npc) = {
        let frame = FRAME.try_lock()?;
        if let Some(target) = frame.player.filter(|pose| pose.actor.matrix() == parent) {
            (target, false)
        } else if let Some(target) = frame.npcs.owner(input, parent) {
            (target, true)
        } else {
            (frame.player.filter(|_| may_be_player)?, false)
        }
    };
    let player = ACTIVE_PLAYER.load(Ordering::Acquire);
    if !target.actor.is_live() || (npc && (target.actor.address == player || parent == player + site::entity::RIGHT))
        || (!npc && target.actor.address != player) {
        return None;
    }
    let count = engine::rd::<u32>(input + TOTAL);
    let definition = engine::rd::<usize>(input + METADATA);
    let rig = target.find(DrawKey { input, parent, definition, count })?;
    let active = engine::rd::<u32>(input + ACTIVE) as usize;
    if active == 0 || active > MAX_BONES {
        return None;
    }
    let length: extern "C" fn(u32, u32) -> u32 = core::mem::transmute(link::game_addr(site::JIGGLE_POSE_BYTES.rva));
    let bytes = length(count, active as u32) as usize;
    let source = engine::rd::<usize>(input);
    let remap = STRIDE * (2 * active + 1);
    if !engine::plausible(source) || source & 15 != 0 || bytes < remap + count as usize * 4 || bytes > POSE_BYTES {
        return None;
    }
    // LODs can omit every affected bone. Check the original remap before copying.
    let edits = bone_edits(source as *const u8, active, &rig.bones, &target.offsets);
    if edits.iter().all(Option::is_none) {
        return None;
    }
    let scratch = SCRATCH.iter().find(|scratch| {
        scratch
            .busy
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
    })?;
    let slot = Slot(scratch);
    let header = (*scratch.header.get()).0.as_mut_ptr();
    let pose = (*scratch.pose.get()).0.as_mut_ptr();
    core::ptr::copy_nonoverlapping(input as *const u8, header, HEADER_BYTES);
    core::ptr::copy_nonoverlapping(source as *const u8, pose, bytes);
    header.cast::<usize>().write(pose as usize);
    write_bones(pose, &edits);
    PASSES[usize::from(npc)].fetch_add(1, Ordering::Relaxed);
    Some((slot, header as usize))
}

type Edits = [Option<(usize, Vec3)>; TAGS.len()];

unsafe fn bone_edits(pose: *const u8, active: usize, bones: &[u16; TAGS.len()], offsets: &[Vec3; 4]) -> Edits {
    let remap = pose.add(STRIDE * (2 * active + 1)).cast::<i16>();
    let mut edits = [None; TAGS.len()];
    let mut length = 0;
    for (&bone, &(_, side, weight)) in bones.iter().zip(&TAGS) {
        let delta = offsets[side] * weight;
        if bone == NO_BONE || delta.dot(delta) < 0.000_000_04 {
            continue;
        }
        let mapped = remap.add(bone as usize).read() as u16;
        if mapped as usize >= active {
            continue;
        }
        let at = STRIDE * (active + 1 + mapped as usize) + TRANSLATION;
        if edits[..length].iter().flatten().any(|&(prior, _)| prior == at) {
            continue;
        }
        let entry = pose.add(at).cast::<f32>();
        let before = Vec3::new(entry.read(), entry.add(1).read(), entry.add(2).read());
        if before.is_finite() {
            edits[length] = Some((at, before + delta));
            length += 1;
        }
    }
    edits
}

unsafe fn write_bones(pose: *mut u8, edits: &Edits) {
    for &(at, next) in edits.iter().map_while(Option::as_ref) {
        let entry = pose.add(at).cast::<f32>();
        entry.write(next.x);
        entry.add(1).write(next.y);
        entry.add(2).write(next.z);
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BuildParams {
    skeleton: usize,
    output: usize,
    mode: u32,
    _padding: core::mem::MaybeUninit<u32>,
    bones: usize,
    count: u16,
    flags: u8,
    identity: u8,
}

extern "C" fn build_from_params(params: *const BuildParams) -> usize {
    unsafe {
        let original: extern "C" fn(*const BuildParams) -> usize = core::mem::transmute(ORIGINALS[0].load(Ordering::Acquire));
        if !params.is_null() && (*params).mode == 1 {
            if let Some((_slot, skeleton)) = copy_with_motion((*params).skeleton) {
                return original(&BuildParams { skeleton, ..*params });
            }
        }
        original(params)
    }
}

extern "C" fn build_palette(skeleton: usize, out: usize, count: u32, bones: usize) -> usize {
    unsafe {
        let original: extern "C" fn(usize, usize, u32, usize) -> usize = core::mem::transmute(ORIGINALS[1].load(Ordering::Acquire));
        if let Some((_slot, scratch)) = copy_with_motion(skeleton) {
            return original(scratch, out, count, bones);
        }
        original(skeleton, out, count, bones)
    }
}

extern "C" fn allocate_palette(out: usize, skeleton: usize, bones: usize, count: u32, inline: u8) -> usize {
    unsafe {
        let original: extern "C" fn(usize, usize, usize, u32, u8) -> usize = core::mem::transmute(ORIGINALS[2].load(Ordering::Acquire));
        // The out-of-line branch already enters build_palette.
        if inline != 0 {
            if let Some((_slot, scratch)) = copy_with_motion(skeleton) {
                return original(out, scratch, bones, count, inline);
            }
        }
        original(out, skeleton, bones, count, inline)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remapped_joints_move_only_selected_translations() {
        let active = 3;
        let mut pose = Aligned([0; 48 * 8]);
        let source = pose.0;
        let mut bones = [NO_BONE; TAGS.len()];
        bones[0] = 1;
        bones[1] = 1;
        bones[5] = 2;
        let offsets = [Vec3::new(0., 0., 0.1), Vec3::new(0., 0., -0.1), Vec3::ZERO, Vec3::ZERO];
        unsafe {
            let remap = pose.0.as_mut_ptr().add(48 * 7).cast::<i16>();
            remap.add(1).write(2);
            remap.add(2).write(1);
            let edits = bone_edits(pose.0.as_ptr(), active, &bones, &offsets);
            assert!(edits[0].is_some());
            write_bones(pose.0.as_mut_ptr(), &edits);
            let z = |mapped: usize| pose.0.as_ptr().add(48 * (active + 1 + mapped) + 24).cast::<f32>().read();
            assert!((z(2) - 0.074).abs() < 0.0001);
            assert!((z(1) + 0.074).abs() < 0.0001);
            assert_eq!(z(0), 0.0);
            assert_eq!(&pose.0[..48 * 4], &source[..48 * 4]);
        }
    }

    #[test]
    fn palette_that_omits_the_affected_bones_needs_no_copy() {
        let active = 2;
        let mut pose = Aligned([0; 48 * 6]);
        let mut bones = [NO_BONE; TAGS.len()];
        bones[0] = 1;
        let offsets = [Vec3::UP; 4];
        unsafe {
            let remap = pose.0.as_mut_ptr().add(48 * (2 * active + 1)).cast::<i16>();
            remap.add(1).write(-1);
            let edits = bone_edits(pose.0.as_ptr(), active, &bones, &offsets);
            assert!(edits.iter().all(Option::is_none));
        }
    }

    #[test]
    fn npc_poses_keep_shared_rigs_separate_by_owner() {
        let make_target = |address, skeleton, offset| {
            let actor = Actor { address, slot: 0, archetype: 1 };
            let mut rigs = Rigs::default();
            rigs.counts[0] = 1;
            rigs.rigs[0] = Rig { address: skeleton, parent: actor.matrix(), definition: 1, count: 50, ..Rig::EMPTY };
            DrawPose::new(actor, rigs, [Vec3::new(0.0, 0.0, offset); 4]).unwrap()
        };
        let first = make_target(0x1000, 0x5000, 0.01);
        let second = make_target(0x2000, 0x5000, 0.02);
        let mut frame = NpcFrame::default();
        frame.push(second);
        frame.push(first);
        frame.index();
        let filter = npc_filter(&frame);
        let may_match = |key| filter_bits(key).into_iter().all(|(word, bit)| filter[word] & bit != 0);
        assert!(may_match(first.actor.matrix()) && may_match(second.actor.matrix()) && may_match(0x5000));
        assert!(!may_match(0x9000));
        assert!(frame.owner(0x5000, 0).is_none());
        for target in [first, second] {
            let parent = target.actor.matrix();
            let owner = frame.owner(0x9000, parent).unwrap();
            assert_eq!(owner.offsets, target.offsets);
            let key = DrawKey { input: 0x9000, parent, definition: 1, count: 50 };
            assert!(owner.find(key).is_some());
            assert!(owner.find(DrawKey { definition: 2, ..key }).is_none());
        }
    }

    #[test]
    fn render_does_not_wait_for_frame_publication() {
        let frames = FrameStore::new();
        let publisher = frames.lock();
        assert!(frames.try_lock().is_none());
        drop(publisher);
        assert!(frames.try_lock().is_some());
    }
}
