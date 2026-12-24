//! A specific shake owned by the trainer. Use the game's motion and timer without applying its
//! post-processing stack or changing any of the other shakes on the gameplay camera.

use crate::engine::{rd, script_locked, wr};
use crate::link::game_addr;
use zrox_layout::game as g;

const DIRECTOR_SHAKES: usize = 0x240;
const SHAKES_COUNT: usize = 4;
const SHAKES_ITEMS: usize = 8;
const SHAKE_TIMER: usize = 0x18;
const TIMER_KIND: usize = 0x20;
const SHAKE_STARTED: usize = 0x28;
const SHAKE_AMPLITUDE: usize = 0x30;

pub struct Shake {
    director: usize,
    instance: usize,
    started: u32,
    clock: u32,
    previous: u32,
    time_fraction: i64,
}

fn director() -> usize {
    // SAFETY: the verified gameplay camera global.
    unsafe { rd::<usize>(game_addr(g::GAMEPLAY_CAMERA)) }
}

/// Find the slot again under the script lock. The game may have finished or replaced a
/// timed shake since the previous call.
unsafe fn slot(camera: usize, instance: usize) -> Option<usize> {
    let array = camera + DIRECTOR_SHAKES;
    let count = rd::<u32>(array + SHAKES_COUNT);
    let items = rd::<usize>(array + SHAKES_ITEMS);
    if count > 64 || items == 0 { return None; }
    (0..count as usize).map(|index| items + index * size_of::<usize>())
        .find(|&p| rd::<usize>(p) == instance)
}

fn clock(kind: u32) -> u32 {
    // SAFETY: the kind comes from the live shake's timer, as in the game's constructor.
    let read: extern "C" fn(u32) -> u32 = unsafe { core::mem::transmute(game_addr(g::CAMERA_SHAKE_CLOCK.rva)) };
    read(kind)
}

impl Shake {
    pub fn start(hash: u32, amplitude: f32) -> Option<Self> {
        script_locked(|| {
            let camera = director();
            if camera == 0 { return None; }
            // SAFETY: this is the implementation of the verified script command. The gameplay
            // director is live, and this is the same lock used by the command handler.
            unsafe {
                let play: extern "C" fn(u32, f32) -> usize = core::mem::transmute(game_addr(g::CAMERA_SHAKE_START.rva));
                let instance = play(hash, amplitude.clamp(0.0, 1.0));
                if instance == 0 { return None; }
                slot(camera, instance)?;
                let timer = rd::<usize>(instance + SHAKE_TIMER);
                let kind = rd::<u32>(timer + TIMER_KIND);
                Some(Self {
                    director: camera,
                    instance,
                    started: rd::<u32>(instance + SHAKE_STARTED),
                    clock: kind,
                    previous: clock(kind),
                    time_fraction: 0,
                })
            }
        })
    }

    /// 50 is normal playback, 100 is double speed, and 0 holds the current motion frame.
    pub fn update(&mut self, speed: u8, amplitude: f32) -> bool {
        script_locked(|| {
            // SAFETY: the object is used only while it is in the original live director's list
            // and still has the start timestamp this handle last observed or wrote.
            unsafe {
                if self.director != director() || slot(self.director, self.instance).is_none()
                    || rd::<u32>(self.instance + SHAKE_STARTED) != self.started
                {
                    return false;
                }
                let now = clock(self.clock);
                let dt = now.wrapping_sub(self.previous).min(250);
                self.previous = now;
                let rate = 50 - i64::from(speed.min(100));
                let offset = self.time_fraction + rate * i64::from(dt);
                self.time_fraction = offset % 50;
                let adjusted = self.started.wrapping_add_signed((offset / 50) as i32);
                if adjusted != self.started {
                    wr::<u32>(self.instance + SHAKE_STARTED, adjusted);
                    self.started = adjusted;
                }
                wr::<f32>(self.instance + SHAKE_AMPLITUDE, amplitude.clamp(0.0, 1.0));
                true
            }
        })
    }

    pub fn stop(self) {
        script_locked(|| {
            if self.director != director() { return; }
            // SAFETY: releasing and compacting the slot in the same order as the native start
            // routine uses to replace an existing shake. Other entries in the list stay active.
            unsafe {
                let Some(at) = slot(self.director, self.instance) else { return };
                if rd::<u32>(self.instance + SHAKE_STARTED) != self.started { return; }
                let release: extern "C" fn(usize, usize) = core::mem::transmute(game_addr(g::CAMERA_SHAKE_RELEASE.rva));
                let remove: extern "C" fn(usize, usize) = core::mem::transmute(game_addr(g::CAMERA_SHAKE_REMOVE.rva));
                release(self.instance, at);
                remove(self.director + DIRECTOR_SHAKES, at);
            }
        });
    }
}
