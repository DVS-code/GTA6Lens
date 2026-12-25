# Changelog

## 0.2.1

- **Much smoother camera** in the Synthesizer and on the phone when other mods
  run beside GTA6Lens: it moves on every frame of the game again. With the
  trainer and one more Z-ROX mod it only moved on about one frame in eight.
- The Synthesizer's live picture runs at up to 60 frames a second (was about 22).
- GTA6Lens keeps its exact timing while its window is behind the game.

## 0.2.0

- **New Synthesizer**, rebuilt from scratch: an editor with a live picture of
  the game and a timeline.
  - Clips you trim, split, move and copy; views on them; Cut, Glide, Whip,
    Zoom and Fade between them; undo for everything.
  - Speed curves with presets (Hero, Bullet, Montage and more), optionally
    slowing the game itself.
  - Fly with W A S D: the camera speeds up and slows down gently, and never
    keeps going when the window loses the keyboard.
  - 13 places on a car, fitted to its size. Ready-made moves. Look at a
    target, hand-held shake.
  - Put props, people and cars into the scene, let them move and play
    animations. Record a drive and film it afterwards.
  - Time of day, weather, traffic, no HUD.
  - The phone can film the scene while it plays.
- **Export**: a video with sound, a frame-by-frame smooth video, or a 360°
  video (4K, 5.7K, 8K) with the game's sound that players recognise as 360°.
- **Larp-More-Better**: found like larp and darner, and Launch game starts it.
- **VITrainer by Mercy is bundled**: it loads together with the camera, and a switch on
  the Camera page turns it off. Both run, whichever came first.
- Runs beside other Z-ROX mods when they were loaded first.
- The camera comes back by itself after the PC stalled for a moment.
- The Synthesizer and the phone say why the camera waits, for example right after
  loading in, when the game holds its own camera until you drive or walk.
- Neither mod writes a log into the game folder.
- Finds the game when it runs under larp.
- Camera mod: shared block version 3 (the scene, and what the camera sees).
  Built on the Z-ROX 0.2.7 that VITrainer 1.0 carries.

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
