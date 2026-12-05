# Interfaces Z-ROX should offer: prioritized plan

A combined wish list of the interfaces established GTA V modding frameworks give script authors,
merged, deduplicated and grouped into **work packages**: features that share the same underlying
engine work and are built together. Packages are in priority order; each names what it depends on.

The aim: once P0 is done, every later package is mostly thin, documented wrappers and needs no new
reversing.

Legend: **have** = in the SDK today, **part** = partly there, blank = missing.

---

## P0: Foundations (blocks everything else)

### WP1. Command invocation

The game's script command set, callable by hash. Every framework is built on this; it turns most of
the list below into wrappers instead of reversing jobs.

| Interface | Z-ROX |
|---|---|
| Spike first: prove a command can be called safely from the cheat-input hook (thread / script context) | |
| `call::<R>(hash, args)`; typed in/out pointer arguments (int, float, vec3, string); results as int / float / vec3 / string | |
| Command table lookup for the supported build, verified by the patcher like every other address | |
| Name database: hash ↔ name, namespaces, parameter types; generated typed wrappers (`ped::set_into_vehicle(...)`) and a reference page | |
| Script globals: `global_ptr(id)`, typed read / write | |
| Game build query; `minimum_build` on a mod | part (patcher refuses) |

Example mod: a command console that calls any command by name.

### WP2. Entities and handles

| Interface | Z-ROX |
|---|---|
| Script handle ↔ entity pointer, wrapped in Z-ROX's safe, generation-checked handles | part |
| Pool enumeration: all / nearby / closest peds, vehicles, objects, pickups, projectiles; counts and capacities | part (`Pool::live`, `nearest_vehicle`) |
| Common entity surface: position, rotation, velocity, heading, health, proofs, visible, alpha, collision, freeze, attach / detach, forces | part |
| Lifecycle: persistent / let the game clean up, delete | |
| Raw escape hatch: entity address, `find_pattern(sig)`, typed read / write | part (internal) |

Depends on WP1 for handles. Example mod: entity inspector (nearest entity, its model and state).

### WP3. Scheduler and mod lifecycle

| Interface | Z-ROX |
|---|---|
| Wait inside an action; `after(ms)`, `every(ms)`; await a condition or a model with a timeout | part (internal model retry) |
| On load / on unload (cleanup), pause / resume | part (register only) |
| Mod metadata (name, author, version, support URL), list of loaded mods | |

Runs from the dispatcher's calls, so timers fire at the cheat-input handler's rate. Example mod: a
timed sequence (spawn, wait, drive off, despawn).

---

## P1: The features most mods use

### WP4. Streaming and spawning

| Interface | Z-ROX |
|---|---|
| Request / await / release models, animation dictionaries, clip sets, particle assets, texture dictionaries | part (models) |
| Model queries: valid, loaded, kind (ped / vehicle / object), dimensions | part |
| Create peds (by model or random), objects (static or physics), place on ground | |
| Vehicle spawn with driver / occupants | part (spawn) |
| Collision and scene load around a point (for teleports) | |

Depends on WP1, WP2. Example mod: spawner menu for peds, objects and vehicles.

### WP5. Input and controls

| Interface | Z-ROX |
|---|---|
| Key down / up, held, toggled, chords; rebindable bindings | part (presses, `[keys]`) |
| Controller buttons; game control actions (pressed, just pressed, released, analog value) | |
| Disable / enable a control, inject a control value | |
| On-screen keyboard (text input) | |

Example mod: controller-driven trainer menu.

### WP6. Game UI

Everything through the game's own UI (no overlays in the public repo).

| Interface | Z-ROX |
|---|---|
| Notifications (with icon, title, award style), subtitles, help text | part (`notify`) |
| Menu: lists, sliders, dynamic values, descriptions, instructional buttons, colour panels | part (pages, toggles, search) |
| Blips: entity / point / radius / area; sprite, colour, name, scale, route, flash, category | |
| Scaleform movies: request, call functions, read return values (big messages, timer bars, countdowns) | |
| HUD: show / hide components, radar zoom, minimap position and shape | |
| Text table: get / add / replace labels | part (get) |

Depends on WP1. Example mod: a blip-and-route helper with a big-message banner.

### WP7. Player and ped state

| Interface | Z-ROX |
|---|---|
| Teleport, health, armour, revive, invincibility and per-damage-type proofs | have / part |
| Wanted: level, max, police ignore, everyone ignores | have (most) |
| Stamina, run / swim multipliers, fall damage, super jump, explosive / fire ammo | part |
| Change player model, clone a ped | |
| Ped config and reset flags, ragdoll on / off | |

Depends on WP1, WP2. Example mod: extends the trainer.

### WP8. Vehicles

| Interface | Z-ROX |
|---|---|
| Repair, flip, boost, damage proofs, health values | have (most) |
| Occupants, seats, warp into seat | |
| Engine on / off, gear, RPM, throttle, power and torque multipliers, lights, siren, horn, doors, windows, locks, dirt | |
| Mods and paint: mod kit, slots and names, colours, wheels, liveries, plates, neon, tyre smoke, extras | |
| Handling by field name, per vehicle and per model; reset | |
| Wheels: size, width, camber, track width, suspension, traction, burst | |

Depends on WP1, WP2. Example mod: vehicle customizer.

### WP9. Weapons

| Interface | Z-ROX |
|---|---|
| Give, remove, select, drop, has, current, list | have (give, has, list) |
| Ammo, clip, max, infinite ammo / clip | part |
| Components and tints | |
| Weapon data: damage, range, spread, recoil, reload rate | |

Depends on WP1, WP2. Example mod: loadout presets.

---

## P2: World building and gameplay systems

### WP10. World state

| Interface | Z-ROX |
|---|---|
| Clock (date, minutes per game hour), weather transitions and levels, wind, lightning, blackout, gravity | part |
| Population density and budgets, clear area by kind (police, objects, projectiles) | part |
| Explosions, fires, bullets from a point | |
| Interiors: rooms, entity sets, pin in memory; map groups load / unload | |
| Timecycle modifiers, lights | |

Example mod: world editor (weather, time, density, interiors).

### WP11. Queries and physics

| Interface | Z-ROX |
|---|---|
| Shape tests: ray, capsule, sphere, box; hit position, normal, entity, material | |
| Ground and water height | part (ground) |
| Path nodes: road / sidewalk positions, street and zone names | |
| Ropes, particle effects | |

Example mod: "what am I looking at" and a street-name display.

### WP12. Tasks and AI

| Interface | Z-ROX |
|---|---|
| Movement, vehicle driving, combat, animation, scenario tasks | |
| Task sequences, status, wait for completion, clear | |
| Groups, formations, relationship groups, combat attributes | |

Depends on WP1, WP2, WP3, WP4. Example mod: a bodyguard squad.

### WP13. Camera

| Interface | Z-ROX |
|---|---|
| Gameplay camera: position, rotation, field of view, shake, view mode | |
| Script cameras: create, render with interpolation, point at, attach, depth of field | |
| Focus override, disable idle camera | |

Example mod: free camera / photo mode.

### WP14. Events

No frame hook in the public repo, so events are synthesized: the dispatcher diffs state between
its calls and raises the change.

| Interface | Z-ROX |
|---|---|
| Local events between mods, with arguments; named exports (cross-mod calls) | |
| Entity created / destroyed (pool diff) | |
| Player: spawned, died, model changed, entered / left / switched seat | |
| Weapon changed, wanted level changed, interior changed, waypoint set / reached | |
| Entered / left a zone | |
| Damage dealt / taken, engine game events relayed by name (needs an engine hook; later) | |

Depends on WP2, WP3. Example mod: a kill / death counter.

---

## P3: Content and tooling

### WP15. Assets and data files

Patch-time, in the launcher; no run-time hook needed.

| Interface | Z-ROX |
|---|---|
| Asset overlay: a mod ships files that replace or add game files by path; originals untouched | |
| Data-file registration: handling, vehicle, weapon, ped, carcols, timecycle, scenario and other metadata files load as if built in | |
| Texture replacement by dictionary and name | |

Example mod: an add-on vehicle with its own handling.

### WP16. Storage and settings

| Interface | Z-ROX |
|---|---|
| Settings (typed get with default) | have |
| Settings write-back, sections, enumerate keys | |
| Persistent key-value store per mod | |
| Read files from the mod's own folder | |

Example mod: saved teleport locations.

### WP17. Developer tooling

| Interface | Z-ROX |
|---|---|
| In-game console with registered commands and completion (through the game's UI) | |
| Mod reload without restarting the game (development) | have (`zrox::hot`, `docs/hot-reload.md`) |
| Profiler scopes and timing | |
| Logging, hashing, math | have / part |

### WP18. Audio, appearance, stats

| Interface | Z-ROX |
|---|---|
| Sounds (frontend, position, entity), music events, radio station | |
| Ped appearance: components, props, head blend, face, overlays, tattoos, walk styles | |
| Stats by name, save game, config flags | |
| Trains and tracks | |

Example mod: an outfit editor.

---

## Order of work

1. **WP1 spike.** Can a command run from the cheat-input hook? The answer decides how everything
   else is built.
2. **WP1, WP2, WP3** together: commands, handles and waiting form one foundation.
3. **WP4 + WP6**: spawning plus blips and notifications give the first visible new mods.
4. **WP5, WP7, WP8, WP9**: these extend the trainer and can run in parallel.
5. **P2** packages, with **WP14** (events) once handles and the scheduler are stable.
6. **P3**, with **WP15** independent of everything (patch-time only).
