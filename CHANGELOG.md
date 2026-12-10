# Changelog

## Unreleased

- **Synthesizer** (desktop, new Synthesizer page): camera moves made of
  keys on a timeline. Press Key and the camera on screen becomes a key; Play,
  Stop, Loop, shots that stay in the world or ride on the car, smooth /
  straight / hold keys, drag to retime, undo, and named sequences.
- **Takes**: record the scene around the player (clock, camera, player,
  vehicles, people) into named `.g6take` files. Reset puts the world back to
  the first frame; Play acts it out again with stand-ins driven the way
  SMMP-VI shows remote players. Documented in docs/TAKES.md.
- Camera mod: shared block version 2 (the scene part). Z-ROX updated to
  0.2.7.

## 0.1.0

First version of GTA6Lens: HorizonLens brought to GTA VI.

- Phone camera in GTA VI 1.0.2.1 (through darner): Car View (rides with your
  vehicle) and Freecam (walk the camera anywhere), with live view and
  recording.
- Own camera mod (Z-ROX, Rust) and loader: linked into the running game in
  memory, nothing in the game folder changes. The loader checks the game
  build first and won't replace another Z-ROX mod.
- Smooth camera: the app sends timed poses and the mod plays them back a
  little behind real time, so the camera glides between game ticks.
- New camera rig (`gta6lens/rig.py`) with its own Car View mounts, Freecam
  speeds, lens, Stabilization, walking and vehicle motion, and a phone
  message format with named fields.
- A clean, minimal look on the PC and the phone, and a new icon.
- Not in this version: the cinematic sequencer (coming later). HorizonLens's
  air suspension, remote car viewer and Player Tracking were removed.
