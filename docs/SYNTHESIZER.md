# The Synthesizer

Camera shots, props, people and cars on a timeline, played live in GTA VI and
exported as video or 360° video. Open **Synthesizer** in the sidebar.

## Your first shot

1. Press **Connect** (load into story mode first).
2. Drag the picture to look around. Fly with **W A S D**, **Q / E** down and up.
3. Press **K** to keep the view. Fly somewhere else, press **K** again.
4. Press **Space**.

That's a camera move. **Export** makes it a video.

## The page

| Where | What |
|---|---|
| Left | What you can add: **Shots**, **Props**, **People**, **Cars**, **World** |
| Middle | The game's picture. **Map** shows the scene from above, **Grid** adds thirds |
| Right | Whatever you clicked: a clip, a view, a transition, a person |
| Bottom | The timeline: the camera's clips, and a lane for everything in the scene |

**Scene / Phone / Game** under the picture says who has the camera. With
**Phone**, the scene plays and you film it by hand.

## Shots

- **New shot from this view** starts a clip where you are.
- **On a car**: click where the camera sits. Driver, Passenger, Bonnet, Bumper,
  Roof, Window, Wheel, Boot, Chase, Rear low, Lead, Side and Face, fitted to
  the size of the car. Works on your car and on cars in the scene. Fly from there and press
  K to set your own spot.
- **Moves**: push in, pull out, slide, orbit, crane, dolly zoom, from the view
  you have.

## The timeline

- Drag a clip's edge to trim it, its middle to move it. **Ctrl+B** splits at
  the playhead, **Ctrl+D** copies, **Delete** removes.
- White diamonds are views: drag one to change when the camera gets there.
- The square between two clips is the transition: **Cut**, **Glide** (one
  smooth flight between the shots), **Whip**, **Zoom**, **Fade**.
- Wheel zooms, Shift + wheel scrolls.

## A clip

- **Speed**: Normal, Montage, Hero, Bullet, Ramp up, Ramp down, Jump, or pull
  the points of the curve. By default only the camera changes pace; **World >
  Slow motion** slows the whole game with it.
- **Look at** keeps you, a car or a person in the middle.
- **Shake** adds a hand-held feel.
- A view's **Flow / Stop / Straight / Hold** says how the camera passes it.

## Props, people and cars

Search, pick one and press **Add**: it lands where the camera looks. Go to a
later moment and place it again, and it moves there in between. People can
play the game's animations. The game knows some props only in parts of the
map; those are listed as "elsewhere".

**Record a drive**: drive (or walk) in the game, press **Stop recording**, and
the scene has a car that drives exactly that. Film it, or record another one
beside it.

**World** sets time of day, weather and traffic, and hides the HUD. "No traffic"
takes away the game's own drivers and passers-by, never parked cars or your cast.
Everything is put back when you leave the page.

## Export

| | |
|---|---|
| **Video** | Plays the scene once and records it, with the game's sound |
| **Smooth video** | Frame by frame with the game's time standing still: even, however slow the PC. No sound |
| **360° video** | Looks six ways for every frame and joins them into a 4K, 5.7K or 8K 360° video, marked so YouTube, VLC and 360 editors recognise it. The scene first plays once at normal speed to record the game's sound (only the game's, nothing else on the PC; Windows 10 2004 or newer) |

Keep the game open while it exports. You can use other windows, but don't
minimise the game. Files go to `Videos\GTA6Lens`.

## Keys

| | |
|---|---|
| W A S D, Q E | Fly (it speeds up the longer you hold) |
| Shift, Ctrl | Faster, slower |
| Arrows, Z X, R | Look, roll, level |
| Drag, wheel on the picture | Look, zoom |
| K | Keep this view |
| Space, Home, End | Play / pause, start, end |
| , . | One frame back, on |
| Ctrl+Z, Ctrl+Y | Undo, redo |
| Ctrl+B, Ctrl+D, Ctrl+S, Delete | Split, copy, save, remove |

## Files

Scenes are JSON in `%LOCALAPPDATA%\GTA6Lens\scenes`. Unsaved work is kept
and comes back when you open the app again.

## How it is built

| File | |
|---|---|
| `scene.py`, `curves.py`, `geom.py` | The scene and its maths: where everything is at a moment |
| `director.py` | Plays it 90 times a second; flying, mounts, drives |
| `editor_ui.py`, `timeline.py`, `widgets.py` | The page |
| `picture.py`, `export.py`, `pano.py` | The game's picture, exports, 360° stitching |
| `mod/src/scene.rs` | In the game: spawns and moves the cast, time, weather, HUD |

Everything is a function of the playhead, so scrubbing shows what playing will.
