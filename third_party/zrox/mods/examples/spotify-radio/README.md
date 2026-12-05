# Z-ROX Spotify Radio

Link your Spotify account to GTA VI's in-game car radio.

## How it works

Z-ROX mods are freestanding `#![no_std]` DLLs with no network imports, so this mod ships as two small pieces that talk over atomic files in `<game folder>\mods\zrox-spotify-radio\`:

1. **`zrox_spotify_radio.dll`** — runs inside GTA VI. Watches your vehicle and radio wheel, auto-plays/pauses Spotify, displays **Now Playing** notifications, and gives you an in-game menu (`F3`), hotkeys, and console commands.
2. **`zrox-spotify-bridge.exe`** — lightweight companion process that handles Spotify OAuth 2.0 (PKCE — no client secret needed) and talks to the Spotify Web API to control your Spotify Desktop / Web / Mobile player.

By default (**Radio OFF = Spotify** mode), tuning the in-game car radio wheel to **OFF** starts Spotify so GTA's own radio never talks over your music. Switching to a GTA station or stepping out of the car pauses Spotify automatically.

> **Note:** Spotify's Web API requires **Spotify Premium** for remote playback control (play/pause/skip/volume/playlists).

## 1. Create a free Spotify App (one-time)

1. Open the [Spotify Developer Dashboard](https://developer.spotify.com/dashboard) and click **Create app**.
2. Set **Redirect URI** to:
   ```
   http://127.0.0.1:8888/callback
   ```
3. Under **Which API/SDKs are you planning to use?**, check **Web API**, then save.
4. Copy the **Client ID** from your app's settings page (you do not need the Client Secret).

## 2. Build

From the repo root:

```sh
# Build the in-game mod DLL:
cd mods/examples/spotify-radio && cargo build --release
# -> target/x86_64-pc-windows-msvc/release/zrox_spotify_radio.dll

# Build the companion bridge (Windows .exe on macOS/Linux with mingw, or native):
cd mods/examples/spotify-radio-bridge
cargo build --release --target x86_64-pc-windows-gnu
# -> target/x86_64-pc-windows-gnu/release/zrox-spotify-bridge.exe
```

## 3. Install & Run

1. Copy `zrox_spotify_radio.dll` (and optionally `zrox-spotify-radio.toml`) into `<game folder>\mods\`.
2. Copy `zrox-spotify-bridge.exe` into `<game folder>\`.
3. Open Spotify on your PC (or phone/web player) and start any track once so Spotify registers an active device.
4. Run the bridge once with your Client ID:
   ```cmd
   zrox-spotify-bridge.exe --client-id YOUR_CLIENT_ID
   ```
   Your browser opens to authorize Spotify. After that, `spotify-bridge.toml` and `spotify-tokens.toml` are saved next to the bridge, so next time you can just double-click `zrox-spotify-bridge.exe` before launching `zrox.exe`.

## Controls

| Action | Default Key |
|---|---|
| Open Spotify Radio Menu | `F3` |
| Play / Pause | `Ctrl+Shift+Space` |
| Next Track | `Ctrl+Right` |
| Previous Track | `Ctrl+Left` |
| Volume Up (+10%) | `Ctrl+Up` |
| Volume Down (-10%) | `Ctrl+Down` |

All keys can be rebound in `mods\zrox-spotify-radio.toml` or `zrox.toml`.

## Console Commands

With `zrox_console` installed:

- `spotify_status`
- `spotify_play` / `spotify_pause` / `spotify_toggle`
- `spotify_next` / `spotify_prev`
- `spotify_vol <0-100>`
- `spotify_mode <off|station|vehicle|always|manual>`
- `spotify_playlist <number>`
