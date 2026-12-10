# GTA6Lens

Use your phone as a hand-held camera inside **Grand Theft Auto VI** on PC
(the game file run through darner). The game streams live to the phone, and
recordings are saved on the PC.

Point the phone and the in-game camera points with it. With an AR-capable
phone, walk, lean and crouch and the camera moves with you. Recordings are
saved on the PC with the game's sound.

## Features

- **Car View**: ride along in whatever you're driving. The presets are
  Passenger, Driver, Window, Bumper, Wheel and GAP (a wide chase camera
  behind the car). Move each one with the stick and the height control, and
  it's saved per preset.
- **Freecam**: walk the camera anywhere with the stick and height control:
  on foot, around your car, down the street. Options: Run, Steadycam and
  Drone Inertia.
- **Position tracking**: Android Chrome with ARCore (WebXR) and the iPhone
  app (ARKit). Other phones track rotation only.
- **Gap Cam**:
  - Static Gap Cam: put the phone down and drive.
  - Dynamic Gap Cam: zooms out smoothly with speed.
- **Shooting tools**:
  - **Lock** for dolly and slider shots.
  - An on-screen **zoom slider**.
  - A **Hide** button that leaves only the picture on the phone.
  - Optional: **floating joystick**, **touch look**, **grid lines** and
    **Free Zoom** (0.5x to 8x).
- **Stabilization**: Smoothing (Standard or Cinematic), **Level Horizon**
  and **Handheld Feel**.
- **Synthesizer** (on the PC): a timeline of camera moves. Frame a shot,
  press Key, and the camera on screen becomes a key. Three keys and Play is a
  camera move. Shots fly through the world or ride on your car; keys ease
  smoothly or cut. See [docs/SYNTHESIZER.md](docs/SYNTHESIZER.md).
- **Takes**: record the whole scene (time of day, camera, you, the cars and
  people around you). Reset puts the world back to its first frame, and Play
  acts it out again, so you can film the same moment with new camera moves.
  See [docs/TAKES.md](docs/TAKES.md) for what comes back exactly and what
  doesn't.
- **Recording** on the PC with game sound, in three qualities:
  - Standard: the live view.
  - High: 1080x1920.
  - Max: the game's full resolution.

## Download and use

Download the Windows app (and the iPhone app) from
[Releases](https://github.com/DVS-code/GTA6Lens/releases).

1. Run `Allow-Firewall.bat` once. Your Wi-Fi must be set to Private.
2. Start GTA VI through darner, or use **Launch game**, and load into story
   mode.
3. Run `GTA6Lens.exe`, press **Start** and scan the QR code with your phone.
   The phone must be on the same Wi-Fi as the PC.

**Requirements:**

- Windows 10 or 11 (64-bit).
- GTA VI 1.0.2.1 (`game_scarlett_master.exe`) running through darner.
- A phone on the same Wi-Fi: an iPhone (Safari or the GTA6Lens app) or an
  Android phone (Chrome).

Problems? Run `Self-Test.bat` with GTA6Lens open and send the report.

## How it works

| Part | Where | What it does |
|---|---|---|
| PC app | `gta6lens/` (Python, PySide6) | Finds the game (`game.py`) and loads the camera mod into it (`companion.py`). Drives the camera through the mod's shared memory block (`camlink.py`). Also captures and streams the game window, runs the phone's web server and records. |
| Camera rig | `gta6lens/rig.py` | Turns the phone's messages into camera shots 90 times a second: Car View mounts, Freecam walking, the lens, the motion effects, Stabilization and Dynamic Gap Cam. |
| Synthesizer and Takes | `gta6lens/synth.py`, `takes.py`, `studio.py`, `studio_ui.py` | Camera keys on a timeline, scene takes, and the 60 Hz loop that plays both. |
| Phone page | `web/` | Served by the PC over HTTPS on the LAN. Has the controls, the live view (WebRTC through MediaMTX) and tracking. |
| iPhone app | `ios/` | The same page in a web view, plus ARKit position tracking. |
| Camera mod | `mod/` | `gta6lens_cam.dll`, a [Z-ROX](third_party/zrox) mod (Rust, `no_std`). Once per game tick it shows a script camera at the phone's pose: in the world (Freecam) or attached to your vehicle (Car View). It also publishes the gameplay camera, the player and the vehicle for the app, captures the scene for Takes, and drives the stand-ins when a take plays (`mod/src/scene.rs`). |
| Loader | `injector/` | `gta6lens-inject.exe`, a fork of Z-ROX's injector. It links the camera mod into the running game in memory, and nothing on disk changes. It checks the game build first, and it refuses to replace another Z-ROX mod that is already loaded. |

The app and the mod talk through a 1 KiB block at a fixed address in the
game process. The app writes timed camera poses under a seqlock. The mod
plays them back a little behind real time, so the camera stays smooth even
though the game ticks at its own pace.

## Build from source

```
py -3.12 -m pip install -r requirements.txt
powershell -ExecutionPolicy Bypass -File packaging\fetch-runtimes.ps1
build-native.bat
py -3.12 run.py
```

- `fetch-runtimes.ps1` downloads FFmpeg and MediaMTX into `vendor\`.
- `build-native.bat` builds the camera mod and its loader into
  `vendor\companion\` (they aren't in the repository). It needs Rust
  (`x86_64-pc-windows-msvc`) and the Visual Studio Build Tools.

Check that the mod links with your game file. This works without the game
running:

```
py -3.12 -m gta6lens.cli check
```

To build the Windows app:

```
py -3.12 -m pip install pyinstaller
py -3.12 -m PyInstaller GTA6Lens.spec --noconfirm --clean --distpath build/out
```

Tests: `py -3.12 -m unittest discover -s tests`.

## Credits

- **Z-ROX** (GPL-3.0-or-later): the camera mod is built on its framework,
  and the loader is a fork of its injector.
- **HorizonLens**: GTA6Lens is its GTA VI port. The phone page, live view
  and recording come from there.
- **FFmpeg**, **MediaMTX**, **Qt / PySide6**, **aiohttp** and the other
  libraries listed in [THIRD-PARTY-NOTICES.txt](packaging/THIRD-PARTY-NOTICES.txt).

## License

Copyright (C) 2026 DVS-code

GTA6Lens is free software: you can redistribute it and/or modify it under
the terms of the GNU General Public License as published by the Free Software
Foundation, either version 3 of the License, or (at your option) any later
version (SPDX: `GPL-3.0-or-later`). See [LICENSE](LICENSE).

GTA6Lens is distributed in the hope that it will be useful, but WITHOUT ANY
WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR
A PARTICULAR PURPOSE. See the GNU General Public License for more details.

The third-party files listed in [THIRD-PARTY-NOTICES.txt](packaging/THIRD-PARTY-NOTICES.txt)
keep their own licenses.

## Disclaimer

GTA6Lens is a fan-made tool. It is not made, endorsed or supported by
Rockstar Games or Take-Two Interactive. Grand Theft Auto is a trademark of
Take-Two Interactive. GTA6Lens loads a camera mod into the game process to
move the camera. Use it at your own risk, and only in story mode.
