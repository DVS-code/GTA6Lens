//! The showcase camera: while you browse clothes, weapons or a vehicle's parts, a camera turns to
//! face what you are changing and frames it, swaying gently (or circling) so the item is seen from
//! a few sides. It lets go (and the game's own camera comes back) as soon as you leave those pages.
//!
//! The camera rides on the character or vehicle and its offsets glide: the game moves it a little
//! on every frame it draws (the mod updates less often than that), with no camera cuts, and a new
//! framing (head, then legs, ...) is eased into rather than jumped to.

use zrox::{Camera, Game, Vec3};

/// The part of a character the camera frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Body {
    Full,
    Head,
    Torso,
    Hands,
    Legs,
    Feet,
    /// The weapon in the character's hands, from the front and a little to the side.
    Weapon,
}

/// The part of a vehicle the camera frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Car {
    Whole,
    Front,
    Rear,
    Side,
    Wheels,
    Roof,
    Interior,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    /// The game's own camera.
    None,
    /// The player character (on foot or seated).
    Player(Body),
    /// The vehicle the player is in.
    Vehicle(Car),
}

/// How long one sway takes at normal speed, in ms, and how far it turns either way at the
/// normal amount, in radians.
const SWAY_MS: f32 = 14_000.0;
const SWAY: f32 = 0.6;
/// A full turn around the vehicle for parts seen from everywhere, at normal speed.
const ORBIT_MS: f32 = 24_000.0;
const BLEND_MS: u32 = 650;

/// How quickly the camera settles on a new framing (seconds to cover about two thirds of the way).
const EASE_S: f32 = 0.18;

/// How the camera moves for one kind of customization. Each value is a 0–100 slider whose
/// middle (50) is the camera's own framing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Style {
    pub on: bool,
    /// How far it sways either way: 0 holds still, 50 about 35°, 100 about 70°.
    pub sway: u8,
    /// How fast it sways (and orbits): 0 holds still, 50 normal, 100 twice as fast.
    pub speed: u8,
    /// How far from what it frames: 0 half as far, 50 normal, 100 one and a half times.
    pub distance: u8,
    /// How high: 0 half a metre lower, 50 normal, 100 half a metre higher.
    pub height: u8,
    /// Circle what it frames instead of swaying (vehicles: on the pages that change all of it).
    pub orbit: bool,
}

impl Style {
    pub const CHARACTER: Style = Style { on: true, sway: 50, speed: 50, distance: 50, height: 50, orbit: false };
    pub const VEHICLE: Style = Style { on: true, sway: 50, speed: 50, distance: 50, height: 50, orbit: true };

    fn sway(self) -> f32 {
        SWAY * f32::from(self.sway) / 50.0
    }

    fn speed(self) -> f32 {
        f32::from(self.speed) / 50.0
    }

    fn distance(self) -> f32 {
        0.5 + f32::from(self.distance) / 100.0
    }

    fn height(self) -> f32 {
        (f32::from(self.height) - 50.0) / 100.0
    }

    fn key(kind: &str, field: &str) -> alloc::string::String {
        alloc::format!("showcase.{kind}.{field}")
    }

    /// The saved style for `kind` ("character" or "vehicle"), or `default`.
    pub fn load(g: &Game<'_>, kind: &str, default: Style) -> Style {
        let store = g.store();
        let number = |field: &str, fallback: u8| store.get(&Self::key(kind, field)).and_then(|v| v.parse::<u8>().ok()).map_or(fallback, |v| v.min(100));
        // The single Showcase Camera switch of earlier versions turns both off.
        let was_on = store.get_bool("pref.showcase").unwrap_or(true);
        Style {
            on: store.get_bool(&Self::key(kind, "on")).unwrap_or(was_on && default.on),
            sway: number("sway", default.sway),
            speed: number("speed", default.speed),
            distance: number("distance", default.distance),
            height: number("height", default.height),
            orbit: store.get_bool(&Self::key(kind, "orbit")).unwrap_or(default.orbit),
        }
    }

    pub fn save(self, g: &Game<'_>, kind: &str) {
        let store = g.store();
        let _ = store.set(&Self::key(kind, "on"), self.on);
        let _ = store.set(&Self::key(kind, "orbit"), self.orbit);
        for (field, value) in [("sway", self.sway), ("speed", self.speed), ("distance", self.distance), ("height", self.height)] {
            let _ = store.set(&Self::key(kind, field), u32::from(value));
        }
    }
}

pub struct Showcase {
    camera: Option<Camera>,
    focus: Focus,
    /// The sway's progress (ms at normal speed) and when it last moved.
    phase: f32,
    last: u64,
    /// How it moves for characters and for vehicles (loaded on first use).
    styles: Option<[Style; 2]>,
    /// The offsets the camera is at now (from what it rides on: where it sits, where it looks),
    /// easing towards the framing's.
    offsets: Option<(Vec3, Vec3)>,
    /// The way the character faced when the camera came on: the camera frames from there, so the
    /// character can turn around in front of it.
    front: Option<f32>,
    /// The character is turned around (its back to the camera).
    turned: bool,
}

impl Default for Showcase {
    fn default() -> Self {
        Self { camera: None, focus: Focus::None, phase: 0.0, last: 0, styles: None, offsets: None, front: None, turned: false }
    }
}

/// A body area for a wardrobe section or slot name.
pub fn body_for(section: &str) -> Body {
    let s = section.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| s.contains(w));
    if has(&["hat", "cap", "helmet", "hair", "beard", "mustache", "stubble", "brow", "lash", "glass", "shade", "mask",
        "ear", "nose", "lip", "make", "face", "eye", "teeth", "grill", "head", "neck", "piercing"]) {
        Body::Head
    } else if has(&["glove", "watch", "bracelet", "ring", "nail", "hand", "wrist"]) {
        Body::Hands
    } else if has(&["shoe", "boot", "sock", "sneaker", "sandal", "feet", "foot", "toe", "anklet", "heel"]) {
        Body::Feet
    } else if has(&["pant", "short", "skirt", "jean", "legging", "bottom", "leg", "hip", "butt", "thigh"]) {
        Body::Legs
    } else if has(&["shirt", "top", "jacket", "coat", "hoodie", "sweat", "vest", "bra", "tank", "dress", "chest",
        "torso", "back", "arm", "necklace", "chain", "bag", "body", "suit", "tattoo", "armor", "holster"]) {
        Body::Torso
    } else {
        Body::Full
    }
}

/// A vehicle area for a part slot's name.
pub fn car_for(slot: &str) -> Car {
    let s = slot.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| s.contains(w));
    if has(&["interior", "seat", "steering", "dash", "stitch", "cabin", "gear knob", "speaker"]) {
        Car::Interior
    } else if has(&["rim", "wheel", "tire", "tyre", "camber", "brake", "caliper", "hub"]) {
        Car::Wheels
    } else if has(&["roof", "aerial", "rack", "light bar", "sunroof"]) {
        Car::Roof
    } else if has(&["rear", "spoiler", "exhaust", "diffuser", "trunk", "tail", "plate", "towing", "truck bed", "wing"]) {
        Car::Rear
    } else if has(&["front", "hood", "bonnet", "grille", "grill", "headlight", "splitter", "bull bar", "bullbar",
        "intake", "snorkel", "skid"]) {
        Car::Front
    } else if has(&["skirt", "door", "mirror", "fender", "livery", "paint", "respray", "window", "tint", "neon", "underglow", "decal"]) {
        Car::Side
    } else {
        Car::Whole
    }
}

impl Showcase {
    pub fn is_active(&self) -> bool {
        self.camera.is_some()
    }

    /// How the camera moves: `[character, vehicle]`.
    pub fn styles(&mut self, g: &Game<'_>) -> [Style; 2] {
        *self.styles.get_or_insert_with(|| {
            [Style::load(g, "character", Style::CHARACTER), Style::load(g, "vehicle", Style::VEHICLE)]
        })
    }

    /// Changes how the camera moves for characters (0) or vehicles (1), and saves it.
    pub fn set_style(&mut self, g: &Game<'_>, which: usize, style: Style) {
        let mut styles = self.styles(g);
        styles[which.min(1)] = style;
        self.styles = Some(styles);
        style.save(g, if which == 0 { "character" } else { "vehicle" });
    }

    /// Frames `focus` (or lets go for [`Focus::None`]); call it every frame the menu is shown.
    pub fn show(&mut self, g: &Game<'_>, focus: Focus) {
        let styles = self.styles(g);
        let focus = match focus {
            Focus::Player(_) if !styles[0].on => Focus::None,
            Focus::Vehicle(_) if !styles[1].on => Focus::None,
            other => other,
        };
        if focus == Focus::None {
            self.release(g);
            return;
        }
        let now = g.now_ms();
        if focus != self.focus {
            self.focus = focus;
            if self.camera.is_none() {
                self.phase = 0.0;
                self.last = now;
            }
        }
        let style = if matches!(focus, Focus::Vehicle(_)) { styles[1] } else { styles[0] };
        let dt = now.saturating_sub(self.last).min(250);
        self.phase += dt as f32 * style.speed();
        self.last = now;
        let Ok(me) = g.player() else { return self.release(g) };
        let entity = match focus {
            Focus::Vehicle(_) => match me.vehicle() {
                Ok(Some(car)) => car.entity(),
                _ => return self.release(g),
            },
            _ => me.entity(),
        };
        let (Ok(at), Ok(heading)) = (entity.position(), entity.heading()) else { return self.release(g) };
        if matches!(focus, Focus::Player(_)) && self.front.is_none() {
            self.front = Some(heading);
        }
        let Some((ride, look)) = self.offsets_for(focus, style, heading) else { return self.release(g) };
        // Ease from where the camera is towards this framing.
        let (ride, look) = match self.offsets {
            Some((r, l)) if self.camera.is_some() => {
                let k = 1.0 - libm::expf(-(dt as f32 / 1000.0) / EASE_S);
                (r + (ride - r) * k, l + (look - l) * k)
            }
            _ => (ride, look),
        };
        self.offsets = Some((ride, look));
        match self.camera {
            Some(camera) if camera.exists() => {
                if !camera.rides_on(&entity) || camera.glide_offsets_smooth(ride, look).is_err() {
                    // On something else (the character got into a car) or lost its ride: set it up
                    // on this one.
                    Camera::stop_gliding();
                    let _ = camera.attach_at_world_offset(&entity, ride);
                    let _ = camera.point_at_world_offset(&entity, look);
                }
                if !camera.is_rendering() {
                    let _ = g.render_cameras(&camera, 0);
                }
            }
            _ => {
                // Another camera of the trainer's (free camera, drift camera) has the screen.
                if g.cameras_rendering() {
                    return;
                }
                let (from, to) = (at + ride, at + look);
                let Ok(camera) = g.create_camera(from, zrox::look_rotation(from, to), 50.0) else { return };
                let _ = camera.attach_at_world_offset(&entity, ride);
                let _ = camera.point_at_world_offset(&entity, look);
                let _ = g.keep_cameras_on_screen(true);
                if g.render_cameras(&camera, BLEND_MS).is_err() {
                    camera.destroy();
                    return;
                }
                self.camera = Some(camera);
            }
        }
    }

    /// Turns the character around in front of the camera (or back to face it). `false` when the
    /// camera isn't showing the character's clothes.
    pub fn turn_around(&mut self, g: &Game<'_>) -> bool {
        if self.camera.is_none() || !matches!(self.focus, Focus::Player(body) if body != Body::Weapon) {
            return false;
        }
        let (Some(front), Ok(me)) = (self.front, g.player()) else { return false };
        self.turned = !self.turned;
        let heading = if self.turned { front + core::f32::consts::PI } else { front };
        let _ = me.turn_to(wrap(heading), Some(2_000));
        true
    }

    /// Gives the screen back to the game's camera.
    pub fn release(&mut self, g: &Game<'_>) {
        self.focus = Focus::None;
        self.offsets = None;
        if let Some(camera) = self.camera.take() {
            Camera::stop_gliding();
            if camera.is_rendering() {
                let _ = g.stop_rendering_cameras(BLEND_MS);
            }
            let _ = g.keep_cameras_on_screen(false);
            camera.destroy();
        }
        // Facing the camera again, the way the character stood.
        if let (true, Some(front), Ok(me)) = (core::mem::take(&mut self.turned), self.front, g.player()) {
            let _ = me.turn_to(wrap(front), Some(2_000));
        }
        self.front = None;
    }

    /// The framing's offsets from what the camera rides on (where it sits, where it looks), in the
    /// world's axes, now.
    fn offsets_for(&self, focus: Focus, style: Style, heading: f32) -> Option<(Vec3, Vec3)> {
        let elapsed = self.phase;
        let sway = style.sway() * libm::sinf(elapsed / SWAY_MS * core::f32::consts::TAU);
        let turn = elapsed / ORBIT_MS * core::f32::consts::TAU;
        let (far, up) = (style.distance(), style.height());
        match focus {
            Focus::None => None,
            Focus::Player(body) => {
                let (height, distance, look) = match body {
                    Body::Full => (0.15, 3.1, 0.0),
                    Body::Head => (0.62, 1.05, 0.6),
                    Body::Torso => (0.3, 1.65, 0.28),
                    Body::Hands => (0.05, 1.35, 0.0),
                    Body::Legs => (-0.35, 1.9, -0.4),
                    Body::Feet => (-0.65, 1.45, -0.85),
                    Body::Weapon => (0.3, 1.55, 0.2),
                };
                // Clothes are framed from the way the character first faced, so it can turn.
                let front = if body == Body::Weapon { heading } else { self.front.unwrap_or(heading) };
                let angle = match body {
                    Body::Weapon => front - 0.7 + sway * 0.5,
                    _ if style.orbit => front + turn,
                    _ => front + sway,
                };
                let forward = Vec3::new(-libm::sinf(angle), libm::cosf(angle), 0.0);
                Some((forward * (distance * far) + Vec3::new(0.0, 0.0, height + up), Vec3::new(0.0, 0.0, look)))
            }
            Focus::Vehicle(area) => {
                let around = |angle: f32, distance: f32, height: f32, look: Vec3| {
                    let a = heading + angle;
                    let dir = Vec3::new(-libm::sinf(a), libm::cosf(a), 0.0);
                    (dir * (distance * far) + Vec3::new(0.0, 0.0, height + up), look)
                };
                let ahead = Vec3::new(-libm::sinf(heading), libm::cosf(heading), 0.0);
                Some(match area {
                    Car::Whole if style.orbit => around(turn, 6.5, 1.7, Vec3::new(0.0, 0.0, 0.3)),
                    // Without the orbit: a three-quarter view from the front, swaying.
                    Car::Whole => around(core::f32::consts::FRAC_PI_4 + sway, 6.5, 1.7, Vec3::new(0.0, 0.0, 0.3)),
                    Car::Front => around(sway * 0.8, 5.0, 1.1, ahead * 1.4 + Vec3::new(0.0, 0.0, 0.2)),
                    Car::Rear => around(core::f32::consts::PI + sway * 0.8, 5.0, 1.2, ahead * -1.4 + Vec3::new(0.0, 0.0, 0.3)),
                    Car::Side => around(core::f32::consts::FRAC_PI_2 + sway, 5.2, 1.2, Vec3::new(0.0, 0.0, 0.2)),
                    Car::Wheels => around(core::f32::consts::FRAC_PI_2 * 0.6 + sway * 0.5, 3.6, 0.35, ahead * 1.2 + Vec3::new(0.0, 0.0, -0.25)),
                    Car::Roof => around(core::f32::consts::FRAC_PI_4 + sway, 5.2, 3.2, Vec3::new(0.0, 0.0, 0.9)),
                    Car::Interior => around(core::f32::consts::FRAC_PI_2 + sway * 0.3, 2.4, 1.3, Vec3::new(0.0, 0.0, 0.4)),
                })
            }
        }
    }
}

/// A heading in the game's range (-π to π).
fn wrap(heading: f32) -> f32 {
    // (libm: a float `%` needs the C runtime's fmodf, which the mod doesn't link.)
    let tau = core::f32::consts::TAU;
    let h = heading - tau * libm::floorf(heading / tau);
    if h > core::f32::consts::PI { h - tau } else { h }
}
