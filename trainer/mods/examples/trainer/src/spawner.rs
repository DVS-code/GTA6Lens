use alloc::{format, vec, vec::Vec};
use core::sync::atomic::{AtomicBool, Ordering};
use zrox::menu::{Page, Row};
use zrox::query::Hits;
use zrox::{Error, Game, Model, Result, ScriptHandle, Vec3};

pub const PAGE: u32 = 345;
const LIMITS: [i64; 6] = [1, 3, 5, 10, 20, 40];
static PENDING: AtomicBool = AtomicBool::new(false);
static SPAWNED: zrox::host::Mutex<Vec<ScriptHandle>> = zrox::host::Mutex::new(Vec::new());

pub struct Request;

impl Request {
    pub fn begin() -> Result<Self> {
        PENDING.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self)
            .map_err(|_| Error::Refused("a vehicle spawn is already underway"))
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        PENDING.store(false, Ordering::Release);
    }
}

pub fn enter_on_spawn(g: &Game<'_>) -> bool {
    g.store().get_bool("spawn_inside").unwrap_or(true)
}

fn limit(g: &Game<'_>) -> usize {
    if super::DELETE_PREVIOUS.load(Ordering::Relaxed) {
        return 1;
    }
    g.store().get_i64("spawn.limit").unwrap_or(20).clamp(1, 40) as usize
}

pub fn page(g: &Game<'_>) -> Page {
    Page::new(PAGE, "Spawn Options", vec![
        Row::toggle("Spawn Inside Vehicle", enter_on_spawn(g))
            .description("Move into the driver's seat when the new vehicle is ready."),
        Row::action("Spawn Limit").detail(format!("{}", limit(g)))
            .description("Retire the oldest trainer-spawned vehicles first. Delete Previous sets this to one."),
        Row::action("Delete Spawned Vehicles")
            .description("Removes vehicles from this spawner, keeping the one you're currently using."),
        Row::action("Placement").detail(if on_road(g) { "On The Road" } else { "Beside You" })
            .description("Looks for clear road nodes for road vehicles. Falls back to a nearby clear spot."),
        Row::toggle("Vehicle Showroom", g.store().get_bool("spawn.showroom").unwrap_or(true))
            .description("Shows a studio image for the highlighted vehicle when the game has one."),
        Row::toggle("Spawned Vehicles Stay Yours", stays_yours(g))
            .description("Spawned vehicles are yours: owned by you, not stolen (the police don't care), unlocked and keyless."),
    ])
}

pub fn stays_yours(g: &Game<'_>) -> bool {
    g.store().get_bool("spawn.yours").unwrap_or(true)
}

/// Makes a spawned vehicle the player's: owned, not stolen, its doors unlocked and no key needed.
pub fn make_yours(g: &Game<'_>, handle: ScriptHandle) {
    use zrox::__private::rt::layout::game as cmd;
    let Some(vehicle) = g.vehicle_from_handle(handle) else { return };
    let mut args = zrox::commands::Args::new();
    args.handle(handle).bool(false);
    // SAFETY: verified natives, with (Handle, bool).
    unsafe { g.call(&cmd::SET_VEHICLE_IS_STOLEN, &args, 0) };
    let mut args = zrox::commands::Args::new();
    args.handle(handle).bool(true);
    unsafe { g.call(&cmd::SET_VEHICLE_HAS_BEEN_OWNED_BY_PLAYER, &args, 0) };
    if let Err(error) = vehicle.clone_key() {
        zrox::log!("spawn: the key wasn't cloned: {error}");
    }
}

pub fn on_road(g: &Game<'_>) -> bool {
    g.store().get_bool("spawn.on_road").unwrap_or(false)
}

pub fn next_limit(g: &Game<'_>) -> Result<()> {
    if super::DELETE_PREVIOUS.load(Ordering::Relaxed) {
        return Err(Error::Refused("turn off Delete Previous to keep more than one spawned vehicle"));
    }
    let current = limit(g) as i64;
    let next = LIMITS.into_iter().find(|&value| value > current).unwrap_or(LIMITS[0]);
    g.store().set("spawn.limit", next)
}

pub fn track(handle: ScriptHandle) {
    SPAWNED.lock().push(handle);
}

/// The vehicle this spawner made last, while it is still in the world.
pub fn latest<'g>(g: &'g Game<'_>) -> Option<zrox::Vehicle<'g>> {
    let handle = *SPAWNED.lock().last()?;
    g.vehicle_from_handle(handle)
}

pub fn trim(g: &Game<'_>, keep_latest: Option<ScriptHandle>, all: bool) -> Result<usize> {
    let current = g.player()?.vehicle()?.map(|v| v.handle()).transpose()?;
    let mut tracked = SPAWNED.lock();
    tracked.retain(|&handle| g.vehicle_from_handle(handle).is_some());
    let mut remove = if all { tracked.len() } else { tracked.len().saturating_sub(limit(g)) };
    let mut deleted = 0;
    tracked.retain(|&handle| {
        if remove == 0 || Some(handle) == current || Some(handle) == keep_latest {
            return true;
        }
        if g.vehicle_from_handle(handle).is_some_and(|v| v.entity().delete().is_ok()) {
            remove -= 1;
            deleted += 1;
            return false;
        }
        true
    });
    Ok(deleted)
}

#[derive(Clone, Copy)]
struct Footprint {
    half_width: f32,
    half_length: f32,
    bottom: f32,
    top: f32,
}

impl Footprint {
    fn vehicle(g: &Game<'_>, model: Model) -> Self {
        super::entity_overlay::bounds(g, model).map_or(
            Self { half_width: 1.4, half_length: 2.8, bottom: -0.7, top: 1.4 },
            |(min, max)| Self {
                half_width: min.x.abs().max(max.x.abs()),
                half_length: min.y.abs().max(max.y.abs()),
                bottom: min.z,
                top: max.z,
            },
        )
    }
}

struct Space {
    center: Vec3,
    forward: Vec3,
    right: Vec3,
    size: Footprint,
}

fn road_node(g: &Game<'_>, probe: Vec3) -> Option<Vec3> {
    #[repr(C, align(16))]
    struct VecOutput([f32; 4]);
    let mut node = VecOutput([f32::NAN; 4]);
    let mut heading = 0.0f32;
    let mut args = zrox::commands::Args::new();
    args.vec3(probe).ptr(&mut node).ptr(&mut heading).i32(1).f32(3.0).bool(false);
    // The verified handler writes an aligned vector and one float through these two pointers.
    let found = unsafe { g.call(&zrox::__private::rt::layout::game::GET_CLOSEST_VEHICLE_NODE, &args, 1) }.bool();
    let at = Vec3::new(node.0[0], node.0[1], node.0[2]);
    (found && at.is_finite()).then_some(at)
}

impl Space {
    fn new(center: Vec3, heading: f32, size: Footprint) -> Self {
        let (sin, cos) = (libm::sinf(heading), libm::cosf(heading));
        Self {
            center,
            forward: Vec3::new(-sin, cos, 0.0),
            right: Vec3::new(cos, sin, 0.0),
            size,
        }
    }

    fn extent(&self, axis: Vec3) -> f32 {
        self.size.half_width * self.right.dot(axis).abs() + self.size.half_length * self.forward.dot(axis).abs()
    }

    fn overlaps(&self, other: &Self) -> bool {
        if self.center.z + self.size.bottom > other.center.z + other.size.top
            || other.center.z + other.size.bottom > self.center.z + self.size.top
        {
            return false;
        }
        let delta = self.center - other.center;
        [self.forward, self.right, other.forward, other.right].into_iter().all(|axis| {
            delta.dot(axis).abs() < self.extent(axis) + other.extent(axis) + 0.75
        })
    }
}

/// Finds room for the whole model and uses a nearby surface when it belongs to the player's level.
pub fn placement(g: &Game<'_>, model: Model) -> Result<(Vec3, f32)> {
    let player = g.player()?;
    let current = player.vehicle()?;
    let reference = current.as_ref().map(|vehicle| vehicle.entity()).unwrap_or_else(|| player.entity());
    let here = reference.position()?;
    let heading = reference.heading()?;
    let size = Footprint::vehicle(g, model);
    let base_size = if current.is_some() {
        Footprint::vehicle(g, reference.model()?)
    } else {
        Footprint { half_width: 0.5, half_length: 0.5, bottom: -0.8, top: 0.9 }
    };
    let base = Space::new(here, heading, base_size);
    let obstacles: Vec<_> = g.nearby_vehicles(120.0)?.into_iter().filter_map(|v| {
        let entity = v.entity();
        Some(Space::new(entity.position().ok()?, entity.heading().ok()?, Footprint::vehicle(g, entity.model().ok()?)))
    }).collect();
    let forward = (size.half_length + base.size.half_length + 1.5).max(5.0);
    let side = size.half_width + base.size.half_width + 1.5;
    let level = here.z + base.size.bottom;
    let clear = |space: &Space| !space.overlaps(&base) && obstacles.iter().all(|other| !space.overlaps(other));
    if on_road(g) && g.vehicle_kinds().into_iter().any(|(candidate, _, class)| {
        candidate == model && matches!(class, 0..=13 | 17..=20 | 23 | 29)
    }) {
        let nodes: Vec<_> = [forward, forward + 12.0, 0.0, -forward].into_iter()
            .filter_map(|distance| road_node(g, here + base.forward * distance))
            .filter(|node| node.distance(here) < 45.0 && (node.z - level).abs() < 3.0)
            .collect();
        for &node in &nodes {
            let other = nodes.iter().copied().find(|next| (4.0..=28.0).contains(&next.distance(node)));
            let orientation = other.map_or(heading, |next| {
                let mut direction = next - node;
                if direction.dot(base.forward) < 0.0 {
                    direction = direction * -1.0;
                }
                zrox::heading_of(direction)
            });
            let at = Vec3::new(node.x, node.y, node.z - size.bottom + 0.45);
            if clear(&Space::new(at, orientation, size)) {
                return Ok((at, orientation));
            }
        }
    }
    for (x, y) in [
        (0.0, forward), (side, 0.0), (-side, 0.0),
        (side, forward), (-side, forward), (0.0, -forward),
        (0.0, 2.0 * forward), (2.0 * side, 0.0), (-2.0 * side, 0.0),
        (side, -forward), (-side, -forward), (0.0, -2.0 * forward),
    ] {
        let at = here + base.right * x + base.forward * y;
        let surface = g.raycast(
            Vec3::new(at.x, at.y, level + 2.0),
            Vec3::new(at.x, at.y, level - 3.0),
            Hits::MAP | Hits::OBJECTS,
            None,
        )?;
        let floor = match surface {
            Some(hit) if hit.normal.z > 0.65 => hit.position.z,
            Some(_) => continue,
            None => level,
        };
        let at = Vec3::new(at.x, at.y, floor - size.bottom + 0.45);
        let space = Space::new(at, heading, size);
        if clear(&space) {
            return Ok((at, heading));
        }
    }
    Err(Error::Refused("there is no clear space for this vehicle nearby"))
}
