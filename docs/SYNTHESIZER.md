# The Synthesizer: camera moves from keys

Open **Synthesizer** in the desktop app's sidebar.

## Your first move, in under a minute

1. Frame a shot. Use your phone (session running) or just the game's own
   camera.
2. Press **Key** (or **K**). The camera on screen becomes a key at the
   playhead, and the playhead moves on 3 seconds.
3. Move the camera somewhere else and press **Key**. Do it once more.
4. Press **Play** (or **Space**). The camera flies through your three keys,
   easing out of the first and into the last.

**Stop** (or **Home**) hands the camera back to your phone or the game.

## The timeline

- **Camera track.** Shots are blocks and keys are diamonds.
  - Click a key to select it and see that moment in game.
  - Drag a key to retime it.
  - Drag a shot's right edge to hold its last key longer.
- **Scene track.** The take that plays along (see [TAKES.md](TAKES.md)).
- **Ruler.** Click or drag to move the playhead. While stopped, the camera
  shows that moment in game.
- **Navigating.** The mouse wheel zooms around the pointer, Shift + wheel
  scrolls, and a double-click on empty space fits everything in view.
- **Shortcuts.** **Delete** removes the selected key (or, with none selected,
  the shot under the playhead). **Ctrl+Z / Ctrl+Y** undo and redo.

### Shots: world or car

**+ Shot** starts a new shot after the current one, and the next Key lands in
it. The box beside it picks the kind:
- **Stays in the world.** Keys are places in the world. The camera flies
  through them whatever the player does.
- **Rides on the car.** Keys are offsets from the player's vehicle, and the
  look is relative to it. The camera moves with the car, like a rig bolted on.
  Pressing Key in such a shot needs the player in a vehicle.

### The selected key

The panel under the timeline edits the selected key:
- **Time**.
- **Position.** In world metres, or right / forward / up metres on the car.
- **Yaw / pitch / roll.** In degrees.
- **FOV.**
- **Leaves.** How the camera leaves the key:
  - **Smooth:** a curve that carries its speed through the key.
  - **Straight:** a line at constant speed.
  - **Hold, then cut:** stays until the next key.
- **Use camera on screen.** Re-takes the selected key from the current camera.

**Loop** replays the sequence from the start when it ends.

Sequences are saved by name with **Save**, opened with **Open…**, and kept in
`%LOCALAPPDATA%\GTA6Lens\sequences\` as JSON. A sequence remembers the take
that plays along with it.

## How the camera moves between keys

All keys are kept in GTA VI's own frame, so a key goes to the camera mod
unchanged:
- **Position and FOV:** a cubic Hermite through the keys. Each key's tangent
  comes from its neighbours and their times, so speed carries smoothly through
  a key even when the keys are unevenly spaced.
- **Rotation:** Shoemake's squad (smooth turns, no kink at a key).
- **The ends of a shot:** at rest, so it eases in and out.

Everything is a function of the playhead: scrubbing shows exactly what
playback will.

## Where it lives, and why the desktop

The editor is on the PC:
- a timeline needs width, precise dragging and a mouse wheel;
- the phone is busy being the camera.

The workflow keeps them apart: frame the shot on the phone, press Key on the
PC. While the Synthesizer or a take plays, the phone's camera steps aside;
Stop gives it back. Code: `gta6lens/synth.py` (model), `gta6lens/studio.py`
(playback loop), `gta6lens/studio_ui.py` (page).

## Compared with HorizonLens's sequencer

GTA6Lens's Synthesizer is a re-implementation of the idea, not a copy. Gone:
- Forza-only features: air suspension tracks, Forzavista actions, the RCF6
  camera protocol and car-space constants.
- Per-key "car poses" used to re-derive world paths.

In this version:
- A world shot is simply world keys.
- A car shot rides the vehicle through the camera mod's own attachment.
- Every key is in the game's frame, so nothing is converted twice.
