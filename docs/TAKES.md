# Takes: record, reset, play back the whole scene

A *take* records the scene around the player: the time of day, the camera on
screen, the player, their vehicle, and the people and vehicles around them.
Reset puts the world back to the take's first frame. Play acts the take out
again. You can then film the same moment as many times as you like, with a
different camera move each time (the Synthesizer's shots play over a take).

Code:
- `gta6lens/takes.py`: the model, the recorder, interpolation, files.
- `gta6lens/studio.py`: the 60 Hz loop that records and stages.
- `mod/src/scene.rs`: capture and the stand-ins inside the game.

The puppeting follows SMMP-VI's way of showing remote players and shared traffic.

## Using it

1. In the desktop app, open **Synthesizer**.
2. Press **Record take**, play the scene, and press it again. The take is
   saved as `Take`, `Take 2`, …. Rename it in the Takes panel.
3. **Reset** sets the scene:
   - the clock goes to the take's start;
   - the game's own traffic and passers-by around the player are cleared;
   - the player is put where they started;
   - every recorded vehicle and person gets a stand-in of the same model, at
     its first-frame place.

   The panel says "on stage, ready" once everything has been made.
4. **Play** acts it out, from the playhead.
   - Click the ruler to scrub: the stand-ins jump to that moment.
   - **Stop** puts everything back at the start.
5. **Release** gives the world back to the game:
   - the stand-ins are removed;
   - traffic and the clock return to normal;
   - the player's controls are theirs again.

   Closing GTA6Lens releases the scene too. If GTA6Lens crashes, the mod
   releases it by itself within 3 seconds.

A take with no camera shots on the timeline plays its own recorded camera. Add
shots (Key) and they replace it, so you can re-film the same scene.

## What is recorded, and how often

| What | How often | From |
|---|---|---|
| Actors (player, their vehicle, vehicles, people on foot) | 10 per second | the mod's capture (`Director::capture`) |
| Camera on screen (ours or the game's) | 30 per second | the mod writes it every frame; the app keeps 30 a second |
| Game clock (seconds into the day) | with every actor frame | the game clock (Z-ROX `clock_time`) |

Actors are taken within 90 m of the player, nearest first, at most 128 a
frame. People sitting in vehicles come with their vehicle as its driver's model.

**Why 10 per second for actors.** A stand-in isn't placed exactly every frame:
- vehicles are steered by velocity plus a correction;
- people walk with the game's own movement tasks.

What playback needs from a frame is the path and the speed along it. Each frame
carries velocity as well as position, and playback runs a cubic Hermite through
neighbouring frames using those velocities. At 10 per second this follows a car
at highway speed within centimetres: over 0.1 s the acceleration barely
changes, and the curve's slopes at both ends are the measured velocities.

SMMP-VI shows shared traffic at 5 per second this way. 10 gives headroom for
sharper turns and stops.

A capture scans up to 128 entities on the game's thread. Doing that 30 or 60
times a second would cost game frames for no visible gain.

**Why 30 per second for the camera.** The camera is what you see directly:
- a handheld phone camera has shake and quick turns that 10 per second would
  smooth away;
- it costs nothing extra, because the mod already writes it every frame.

Playback blends between camera samples (position linear, rotation slerp). The
mod shows the camera a few hundredths of a second in the past, between poses,
so the motion is smooth at any frame rate.

## The file: `<name>.g6take`

Takes live in `%LOCALAPPDATA%\GTA6Lens\takes\`. A take is gzip-compressed
UTF-8 JSON:
- about 0.5 to 1.5 MB per minute with a busy street;
- `gzip -dc Name.g6take` shows it as text.

```jsonc
{
  "format": "gta6lens-take",       // always this
  "version": 1,                     // newer versions are refused by older GTA6Lens
  "name": "Pier chase",
  "created": "2026-12-10T14:03:11", // local time, ISO 8601
  "rate": 10,                       // actor frames per second (nominal)
  "radius": 90.0,                   // capture radius, metres
  "duration": 12.4,                 // seconds (informational)
  "times": [0.0, 0.1, 0.2003, ...], // each actor frame's time, seconds from the first
  "clock": [45120, 45120, ...],     // game clock per frame, seconds into the day
  "camera": {
    "rate": 30,
    "t":    [0.0, 0.0333, ...],             // seconds from the first actor frame
    "pos":  [[x, y, z], ...],               // GTA VI world: x east, y north, z up (metres)
    "quat": [[x, y, z, w], ...],            // rotation; matrix columns right, forward, up
    "fov":  [50.0, ...]                     // vertical field of view, degrees
  },
  "actors": [
    {
      "id": 0,                       // unique in the take
      "kind": "player",              // "player" | "vehicle" | "ped"
      "model": "0x3f1c2a8b9e0d4411", // the game's model hash
      "driver": null,                // vehicles: the driver's model hash, or null
      "player_car": false,           // vehicles: the one the player drove
      "start": 0,                    // index into "times" of its first row
      "rows": [                      // one per frame from "start"; null = not seen that frame
        [x, y, z,  pitch, roll, yaw,  vx, vy, vz,  motion, flags, ride],
        null,
        ...
      ]
    }
  ]
}
```

The 12 numbers of a row:
- `x y z`: position, metres, GTA VI world.
- `pitch roll yaw`: radians, the game's order:
  - yaw is the heading (0 north, counter-clockwise);
  - then pitch (nose up);
  - then roll (right side down).

  People store only their heading (yaw).
- `vx vy vz`: velocity, m/s, world axes.
- `motion`: 0 still, 1 walking, 2 running, 3 sprinting, 4 seated in a vehicle.
- `flags`: bit 1 (value 2) = dead.
- `ride`: for the player, the `id` of the vehicle actor they sit in (−1 on foot).

The rules a reader checks (`Take.from_dict`):
- all lists in `camera` are the same length;
- every row has 12 entries, finite numbers;
- `start + len(rows)` never runs past `times`.

An actor's life is its run of rows. One the mod no longer reports leaves the
take at its last row. A pool slot reused by another model becomes a new actor.

## How playback drives the world

The app interpolates the take at the playhead about 60 times a second. It
writes the result into the shared block's scene part (`camlink.write_scene`),
and the mod drives each stand-in toward it:

- **Reset / paused (`SM_HOLD`).**
  - Everything is placed exactly: anything more than 25 cm off is put back.
  - Vehicles are put at their full recorded orientation (Z-ROX `set_rotation`)
    with no velocity or spin.
  - People stand still, facing their heading.
  - The player is seated in their recorded vehicle if they had one.
- **Play (`SM_PLAY`).**
  - Vehicles get the recorded velocity plus 2.5 × the position error per
    second, capped at 10 m/s of correction.
  - Vehicles spin toward the recorded orientation (`SET_ENTITY_ANGULAR_VELOCITY`
    from the axes' cross products).
  - A vehicle snaps into place if it is more than 10 m off, or turned more
    than 0.6 rad away.
  - People, and the player on foot, walk with the game's navigation task to a
    point 0.5 s ahead along their velocity, at the recorded pace (move blend
    ratio from speed: walk, run or sprint and everything between). They get a
    fresh order at least every 0.5 s.
  - When a person stops, they get a stand-still task and turn to their heading.
  - People snap past 4 m, or 2.5 m of height.
- **Throughout.**
  - The game's random and parked traffic densities are held at 0.
  - The game's own ambient vehicles and people within 220 m are removed.
  - The clock is frozen at the take's time.
- Stand-ins appear when their actor appears in the take and are removed when
  it leaves. Up to 4 are made per frame while setting the scene, 2 while
  playing.

## Determinism: what comes back, and what doesn't

This is a re-enactment, not a replay. GTA VI's simulation can't be saved and
rewound from outside: no save-state was found in the RE. So every run of a
take is the game acting it out again from the recording.

**Exact, or very close:**
- The camera.
- The time of day.
- Where every recorded vehicle and person starts.
- The paths of vehicles. They are steered every frame, so they stay within
  centimetres to a few decimetres of the recording at normal speeds.

**Close, but the game's own:**
- How people walk, run and turn. Their animation comes from the game's
  movement for the recorded pace, not from the recording.
- Wheel steering angles, suspension, and body roll from physics.
- A ped in a crowd can take a slightly different line around an obstacle.

**Not reproduced (each skips quietly or warns):**
- **Animations and actions.** Phone calls, fights, getting in and out of
  vehicles, ragdolls, weapon use. The game's per-ped animation and task state
  was mapped in the RE (move-blend ratio and the task tree off
  CPedIntelligence) but has no reader or setter in Z-ROX. Inventing offsets
  for it was ruled out. Stand-ins move; they don't act.
- **Getting in and out of vehicles.** The player is put straight into their
  recorded vehicle, or straight out where the take has them on foot. There is
  no door animation.
- **Passengers.** Only drivers are recorded with their vehicle. The player
  riding as a passenger is put in the driver's seat.
- **Deaths.** A person recorded dead is killed when the take says so (and
  revived if you scrub back). How they died isn't replayed.
- **Weather.** The game exposes no reading of the current weather, only the
  one a mod set. It is left as it is.
- **Damage, doors, lights, sirens, horns, radio and wanted level.** Not
  recorded.
- **Anything beyond 90 m, past 128 actors, or outside the game's streaming.**
  Not in the take. A model the game won't make (some mission-only ones) is
  skipped; the panel says so (`W_SPAWN`).
- **Your controller input.** The player is driven by tasks during playback.
  Leave the controls alone, or they fight the take. Release hands them back.

If the game goes into a cutscene, a menu or loading, the mod gives the world
back at once. When the game comes back, it sets the scene again where the
playhead is.
