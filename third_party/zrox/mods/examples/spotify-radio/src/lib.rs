//! Spotify Radio: link your Spotify account to GTA VI's in-game car radio.
//!
//! Because Z-ROX mods are freestanding `#![no_std]` DLLs with no network imports, this mod pairs
//! with the companion `zrox-spotify-bridge` process via atomic files in
//! `mods\zrox-spotify-radio\`:
//!
//! * **In-game radio sync**: by default (`mode = "off"`), whenever you are in a vehicle and tune
//!   the game's radio wheel to **Radio OFF**, Spotify automatically plays (so GTA's own radio
//!   never talks over your music). Switch to any GTA station or step out of the vehicle and
//!   Spotify automatically pauses. You can also bind a specific GTA station, play in any vehicle,
//!   keep playing on foot ("headphones"), or control manually.
//! * **In-game Menu (`F3`)**: live Now Playing display, Play/Pause, Next/Previous, Spotify
//!   playlist switcher, volume control, radio mode & station binding, and toggles.
//! * **Hotkeys** (rebindable in `zrox.toml` / `mods\zrox-spotify-radio.toml`):
//!   - `F3` — Open Spotify Radio menu
//!   - `Ctrl+Shift+Space` — Play / Pause
//!   - `Ctrl+Right` — Next track
//!   - `Ctrl+Left` — Previous track
//!   - `Ctrl+Up` — Volume up (+10%)
//!   - `Ctrl+Down` — Volume down (-10%)
//! * **Console commands**: `spotify_status`, `spotify_play`, `spotify_pause`, `spotify_toggle`,
//!   `spotify_next`, `spotify_prev`, `spotify_vol <0-100>`, `spotify_mode <mode>`,
//!   `spotify_playlist <index>`.

#![cfg_attr(not(test), no_std)]
#![cfg_attr(test, allow(dead_code))]

extern crate alloc;

pub mod protocol;

use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use protocol::{
    format_command, format_game_state, RadioMode, SpotifyState, CMD_FILE, GAME_STATE_FILE,
    STATE_FILE,
};
use zrox::audio::{self, RadioStation};
use zrox::menu::{Event, Menu, MenuHandler, Page, Row};
use zrox::{Args, Chord, Error, Flow, Game, GameEvent, Key, Mod, Result};

/// The game's HUD sound set and two of its sounds (same as `outfit-editor`).
const MENU_SOUNDS: u32 = 0xC39B_8368;
const SOUND_OK: u32 = 0x2290_93E8;
const SOUND_NO: u32 = 0x9437_2832;

const PAGE_MAIN: u32 = 0;
const PAGE_PLAYLISTS: u32 = 1;
const PAGE_VOLUME: u32 = 2;
const PAGE_MODE: u32 = 3;

const ROW_STATUS: usize = 0;
const ROW_PLAY_PAUSE: usize = 1;
const ROW_NEXT: usize = 2;
const ROW_PREV: usize = 3;
const ROW_PLAYLISTS: usize = 4;
const ROW_VOLUME: usize = 5;
const ROW_MODE: usize = 6;
const ROW_AUTO_PAUSE: usize = 7;
const ROW_TOASTS: usize = 8;
const ROW_SYNC: usize = 9;

const VOLUME_PRESETS: &[u8] = &[0, 15, 30, 45, 60, 75, 90, 100];

const RADIO_POLL_MS: u64 = 350;
const STATE_POLL_MS: u64 = 1000;

#[cfg(not(test))]
zrox::register!(register);

struct Shared {
    mode: RadioMode,
    /// Station hash used when `mode == RadioMode::DedicatedStation`.
    station_hash: u32,
    auto_pause_on_foot: bool,
    toasts: bool,
    /// Monotonic command sequence number written to `cmd.txt`.
    cmd_seq: u64,
    /// Last Spotify state read from `state.txt`.
    spotify: SpotifyState,
    /// Whether `state.txt` has ever been seen from the bridge.
    bridge_seen: bool,
    /// True once we've shown a one-time offline reminder on auto-engage.
    offline_warned: bool,
    /// Last observed `(in_vehicle, spotify_radio_engaged, station_hash)`.
    last_in_vehicle: bool,
    last_engaged: bool,
    last_station_hash: u32,
    /// True if the player manually paused Spotify while engaged; prevents auto-resume until the
    /// player re-engages (e.g. re-enters vehicle or tunes back) or presses Play.
    user_paused: bool,
    /// Last track signature (`"track|artist"`) for change detection and Now Playing toasts.
    last_track_key: String,
    /// Cached volume when Spotify hasn't reported one yet.
    volume: u8,
}

impl Shared {
    fn new() -> Self {
        Self {
            mode: RadioMode::RadioOff,
            station_hash: 0,
            auto_pause_on_foot: true,
            toasts: true,
            cmd_seq: 0,
            spotify: SpotifyState::default(),
            bridge_seen: false,
            offline_warned: false,
            last_in_vehicle: false,
            last_engaged: false,
            last_station_hash: 0,
            user_paused: false,
            last_track_key: String::new(),
            volume: 70,
        }
    }

    fn load_settings(&mut self, g: &Game<'_>) {
        let s = g.settings();
        if let Some(m) = s.get("mode").as_deref().and_then(RadioMode::parse) {
            self.mode = m;
        }
        if let Some(h) = s.get_u64("station_hash") {
            self.station_hash = h as u32;
        }
        if let Some(b) = s.get_bool("auto_pause_on_foot") {
            self.auto_pause_on_foot = b;
        }
        if let Some(b) = s.get_bool("toasts") {
            self.toasts = b;
        }
        if let Some(v) = s.get_u64("volume") {
            self.volume = (v.min(100)) as u8;
        }
    }

    fn save_settings(&self, g: &Game<'_>) {
        let s = g.settings();
        let _ = s.set("mode", self.mode.as_str());
        let _ = s.set("station_hash", &format!("0x{:08X}", self.station_hash));
        let _ = s.set("auto_pause_on_foot", if self.auto_pause_on_foot { "true" } else { "false" });
        let _ = s.set("toasts", if self.toasts { "true" } else { "false" });
        let _ = s.set("volume", &format!("{}", self.volume));
        let _ = s.save();
    }

    fn send_cmd(&mut self, g: &Game<'_>, cmd: &str) -> Result<()> {
        self.cmd_seq = self.cmd_seq.wrapping_add(1).max(1);
        let body = format_command(self.cmd_seq, cmd);
        g.write_mod_file(CMD_FILE, body.as_bytes())?;
        zrox::log!("spotify-radio: sent cmd #{}: {}", self.cmd_seq, cmd);
        Ok(())
    }

    fn write_game_state(&self, g: &Game<'_>, in_vehicle: bool, engaged: bool, station_hash: u32) {
        let body = format_game_state(in_vehicle, engaged, station_hash, self.mode);
        let _ = g.write_mod_file(GAME_STATE_FILE, body.as_bytes());
    }

    /// Evaluates whether Spotify Radio should currently be engaged given the player's vehicle and
    /// active GTA radio station.
    fn is_engaged(&self, in_vehicle: bool, station: Option<RadioStation>) -> bool {
        let off = RadioStation::named("OFF");
        match self.mode {
            RadioMode::RadioOff => {
                if !in_vehicle {
                    return !self.auto_pause_on_foot && self.last_engaged;
                }
                matches!(station, None) || station == Some(off)
            }
            RadioMode::DedicatedStation => {
                if !in_vehicle {
                    return !self.auto_pause_on_foot && self.last_engaged;
                }
                self.station_hash != 0 && station == Some(RadioStation(self.station_hash))
            }
            RadioMode::AlwaysInVehicle => {
                if in_vehicle {
                    true
                } else {
                    !self.auto_pause_on_foot && self.last_engaged
                }
            }
            RadioMode::AlwaysOn => true,
            RadioMode::Manual => false,
        }
    }

    fn poll_radio(&mut self, g: &Game<'_>) {
        let Ok(me) = g.player() else { return };
        let in_vehicle = me.vehicle().ok().flatten().is_some();
        let station = audio::player_radio_station(g);
        let station_hash = station.map_or(0, |s| s.hash());
        let engaged = self.is_engaged(in_vehicle, station);

        let changed = in_vehicle != self.last_in_vehicle
            || engaged != self.last_engaged
            || station_hash != self.last_station_hash;

        if !changed {
            return;
        }

        let prev_engaged = self.last_engaged;
        self.last_in_vehicle = in_vehicle;
        self.last_engaged = engaged;
        self.last_station_hash = station_hash;
        self.write_game_state(g, in_vehicle, engaged, station_hash);

        if self.mode == RadioMode::Manual {
            return;
        }

        if engaged && !prev_engaged {
            // Re-engaging resets manual pause so entering a car or tuning back to Spotify plays.
            self.user_paused = false;
            if !self.bridge_seen {
                self.poll_bridge_state(g);
            }
            if self.bridge_seen && self.spotify.connected {
                if self.send_cmd(g, "play").is_ok() && self.toasts {
                    let np = self.spotify.now_playing_text();
                    if np.is_empty() {
                        let _ = g.notify("Spotify Radio: Playing");
                    } else {
                        let _ = g.notify(&format!("Spotify Radio: {np}"));
                    }
                }
            } else if self.toasts && !self.offline_warned {
                self.offline_warned = true;
                let _ = g.notify("Spotify FM: Start zrox-spotify-bridge.exe to link Spotify");
            }
        } else if !engaged && prev_engaged {
            // Only pause if the bridge is live and we weren't already paused by the user.
            if self.bridge_seen && self.spotify.connected && !self.user_paused {
                let _ = self.send_cmd(g, "pause");
            }
        }
    }

    fn poll_bridge_state(&mut self, g: &Game<'_>) {
        let Ok(text) = g.read_mod_text(STATE_FILE) else { return };
        let next = SpotifyState::parse(&text);
        if next.seq == 0 && !next.connected && next.error.is_empty() {
            return;
        }
        self.bridge_seen = true;
        if next.connected {
            self.offline_warned = false;
        }
        if next.volume > 0 {
            self.volume = next.volume;
        }

        let track_key = format!("{}|{}", next.track, next.artist);
        let track_changed = !next.track.is_empty() && track_key != self.last_track_key;
        if track_changed {
            let first = self.last_track_key.is_empty();
            self.last_track_key = track_key;
            if !first && self.toasts && next.playing {
                let _ = g.notify(&format!("Spotify: {}", next.now_playing_text()));
            }
        }
        self.spotify = next;
    }

    /// Checks whether the companion bridge has reported in and is authorized with Spotify.
    /// Polls `state.txt` once first in case the bridge just came online.
    /// Returns `None` when ready, or `Some(hint)` with a helpful in-game message.
    fn check_bridge_ready(&mut self, g: &Game<'_>) -> Option<String> {
        self.poll_bridge_state(g);
        if !self.bridge_seen {
            return Some("Spotify bridge offline — start zrox-spotify-bridge.exe".to_string());
        }
        if !self.spotify.connected {
            let reason = if self.spotify.error.is_empty() {
                "Spotify not linked — run zrox-spotify-bridge.exe --login"
            } else {
                &self.spotify.error
            };
            return Some(reason.to_string());
        }
        None
    }

    fn toggle_play_pause(&mut self, g: &Game<'_>) -> Result<bool> {
        let want_play = !self.spotify.playing;
        self.user_paused = !want_play;
        self.send_cmd(g, if want_play { "play" } else { "pause" })?;
        self.spotify.playing = want_play;
        Ok(want_play)
    }

    fn adjust_volume(&mut self, g: &Game<'_>, delta: i16) -> Result<u8> {
        let current = if self.bridge_seen { self.spotify.volume } else { self.volume };
        let next = (current as i16 + delta).clamp(0, 100) as u8;
        self.set_volume(g, next)
    }

    fn set_volume(&mut self, g: &Game<'_>, vol: u8) -> Result<u8> {
        let v = vol.min(100);
        self.volume = v;
        self.spotify.volume = v;
        self.send_cmd(g, &format!("volume {v}"))?;
        self.save_settings(g);
        Ok(v)
    }
}

fn beep(g: &Game<'_>, ok: bool) {
    let _ = audio::play_frontend(g, MENU_SOUNDS, if ok { SOUND_OK } else { SOUND_NO });
}

fn register(m: &mut Mod) {
    m.author("Z-ROX")
        .description("Link Spotify to GTA VI's in-game car radio");

    let shared = Rc::new(RefCell::new(Shared::new()));

    // Menu (F3 by default; avoids trainer F4-F12 and console/wardrobe F2).
    m.menu(Key::F3, SpotifyMenu { shared: shared.clone() });

    // Hotkeys (all rebindable via [keys] in zrox.toml or mods\zrox_spotify_radio.toml).
    {
        let s = shared.clone();
        m.action("play_pause", Chord::new(Key::Space).ctrl().shift(), move |g| {
            let mut st = s.borrow_mut();
            if let Some(msg) = st.check_bridge_ready(g) {
                beep(g, false);
                let _ = g.notify(&msg);
                return Ok(());
            }
            let playing = st.toggle_play_pause(g)?;
            beep(g, true);
            let _ = g.notify(if playing { "Spotify: Playing" } else { "Spotify: Paused" });
            Ok(())
        });
    }
    {
        let s = shared.clone();
        m.action("next_track", Chord::new(Key::Right).ctrl(), move |g| {
            let mut st = s.borrow_mut();
            if let Some(msg) = st.check_bridge_ready(g) {
                beep(g, false);
                let _ = g.notify(&msg);
                return Ok(());
            }
            st.send_cmd(g, "next")?;
            beep(g, true);
            let _ = g.notify("Spotify: Next track");
            Ok(())
        });
    }
    {
        let s = shared.clone();
        m.action("prev_track", Chord::new(Key::Left).ctrl(), move |g| {
            let mut st = s.borrow_mut();
            if let Some(msg) = st.check_bridge_ready(g) {
                beep(g, false);
                let _ = g.notify(&msg);
                return Ok(());
            }
            st.send_cmd(g, "prev")?;
            beep(g, true);
            let _ = g.notify("Spotify: Previous track");
            Ok(())
        });
    }
    {
        let s = shared.clone();
        m.action("volume_up", Chord::new(Key::Up).ctrl(), move |g| {
            let mut st = s.borrow_mut();
            let offline_msg = st.check_bridge_ready(g);
            let v = st.adjust_volume(g, 10)?;
            if offline_msg.is_some() {
                beep(g, false);
                let _ = g.notify(&format!("Spotify Volume: {v}% (bridge offline)"));
            } else {
                let _ = g.notify(&format!("Spotify Volume: {v}%"));
            }
            Ok(())
        });
    }
    {
        let s = shared.clone();
        m.action("volume_down", Chord::new(Key::Down).ctrl(), move |g| {
            let mut st = s.borrow_mut();
            let offline_msg = st.check_bridge_ready(g);
            let v = st.adjust_volume(g, -10)?;
            if offline_msg.is_some() {
                beep(g, false);
                let _ = g.notify(&format!("Spotify Volume: {v}% (bridge offline)"));
            } else {
                let _ = g.notify(&format!("Spotify Volume: {v}%"));
            }
            Ok(())
        });
    }

    // React immediately when entering/leaving a vehicle.
    {
        let s = shared.clone();
        m.on_game_event(move |g, ev| {
            if matches!(
                ev,
                GameEvent::EnteredVehicle { .. } | GameEvent::LeftVehicle { .. }
            ) {
                s.borrow_mut().poll_radio(g);
            }
            Ok(())
        });
    }

    // Start background timers once the player is in-game.
    {
        let s = shared.clone();
        m.on_start(move |g| {
            {
                let mut st = s.borrow_mut();
                st.load_settings(g);
                st.poll_bridge_state(g);
                st.poll_radio(g);
                let _ = st.send_cmd(g, "sync");
                zrox::log!(
                    "spotify-radio: started (mode={}, station=0x{:08X}, auto_pause={})",
                    st.mode.as_str(),
                    st.station_hash,
                    st.auto_pause_on_foot
                );
            }
            let s_radio = s.clone();
            g.every(RADIO_POLL_MS, move |g| {
                s_radio.borrow_mut().poll_radio(g);
                Ok(Flow::Continue)
            });
            let s_state = s.clone();
            g.every(STATE_POLL_MS, move |g| {
                s_state.borrow_mut().poll_bridge_state(g);
                Ok(Flow::Continue)
            });
            Ok(())
        });
    }

    // Console commands (usable from zrox_console).
    {
        let s = shared.clone();
        m.command("spotify_status", "show Spotify Radio status", move |_, _| {
            let st = s.borrow();
            let msg = if !st.bridge_seen {
                "bridge not connected (run zrox-spotify-bridge)".to_string()
            } else if !st.spotify.connected {
                format!(
                    "disconnected: {}",
                    if st.spotify.error.is_empty() { "not logged in" } else { &st.spotify.error }
                )
            } else {
                let np = st.spotify.now_playing_text();
                let np = if np.is_empty() { "(nothing playing)" } else { &np };
                format!(
                    "{} | {} | vol {}% | mode={} | device={}",
                    if st.spotify.playing { "Playing" } else { "Paused" },
                    np,
                    st.spotify.volume,
                    st.mode.as_str(),
                    if st.spotify.device.is_empty() { "?" } else { &st.spotify.device }
                )
            };
            Ok(Args::new().with(msg))
        });
    }
    {
        let s = shared.clone();
        m.command("spotify_play", "resume Spotify playback", move |g, _| {
            let mut st = s.borrow_mut();
            st.user_paused = false;
            st.send_cmd(g, "play")?;
            st.spotify.playing = true;
            Ok(Args::new().with("playing"))
        });
    }
    {
        let s = shared.clone();
        m.command("spotify_pause", "pause Spotify playback", move |g, _| {
            let mut st = s.borrow_mut();
            st.user_paused = true;
            st.send_cmd(g, "pause")?;
            st.spotify.playing = false;
            Ok(Args::new().with("paused"))
        });
    }
    {
        let s = shared.clone();
        m.command("spotify_toggle", "toggle Spotify play/pause", move |g, _| {
            let playing = s.borrow_mut().toggle_play_pause(g)?;
            Ok(Args::new().with(if playing { "playing" } else { "paused" }))
        });
    }
    {
        let s = shared.clone();
        m.command("spotify_next", "skip to next Spotify track", move |g, _| {
            s.borrow_mut().send_cmd(g, "next")?;
            Ok(Args::new().with("next"))
        });
    }
    {
        let s = shared.clone();
        m.command("spotify_prev", "go to previous Spotify track", move |g, _| {
            s.borrow_mut().send_cmd(g, "prev")?;
            Ok(Args::new().with("previous"))
        });
    }
    {
        let s = shared.clone();
        m.command("spotify_vol", "<0-100>: set Spotify volume", move |g, a| {
            let v = a
                .int(0)
                .ok_or(Error::InvalidArgument("spotify_vol <0-100>"))?;
            let clamped = v.clamp(0, 100) as u8;
            s.borrow_mut().set_volume(g, clamped)?;
            Ok(Args::new().with(format!("volume {clamped}%")))
        });
    }
    {
        let s = shared.clone();
        m.command(
            "spotify_mode",
            "<off|station|vehicle|always|manual>: set radio trigger mode",
            move |g, a| {
                let name = a
                    .str(0)
                    .ok_or(Error::InvalidArgument("spotify_mode <off|station|vehicle|always|manual>"))?;
                let mode = RadioMode::parse(name)
                    .ok_or(Error::InvalidArgument("unknown mode (off|station|vehicle|always|manual)"))?;
                let mut st = s.borrow_mut();
                st.mode = mode;
                st.save_settings(g);
                st.poll_radio(g);
                Ok(Args::new().with(format!("mode={}", mode.as_str())))
            },
        );
    }
    {
        let s = shared.clone();
        m.command("spotify_playlist", "<number>: play synced playlist by 1-based index", move |g, a| {
            let idx = a
                .int(0)
                .ok_or(Error::InvalidArgument("spotify_playlist <number>"))?;
            let mut st = s.borrow_mut();
            if idx <= 0 || (idx as usize) > st.spotify.playlists.len() {
                return Err(Error::NotFound);
            }
            let pl = st.spotify.playlists[idx as usize - 1].clone();
            st.user_paused = false;
            st.send_cmd(g, &format!("playlist {}", pl.uri))?;
            Ok(Args::new().with(format!("playing {}", pl.name)))
        });
    }

    // Cross-mod export so other mods can inspect the current track.
    {
        let s = shared.clone();
        m.export("now_playing", "-> track, artist, playing", move |_, _| {
            let st = s.borrow();
            Ok(Args::new()
                .with(st.spotify.track.clone())
                .with(st.spotify.artist.clone())
                .with(st.spotify.playing))
        });
    }
}

struct SpotifyMenu {
    shared: Rc<RefCell<Shared>>,
}

impl SpotifyMenu {
    fn main_page(&self) -> Page {
        let st = self.shared.borrow();
        let (status_label, status_detail, status_desc) = if !st.bridge_seen {
            (
                "Bridge: Offline".to_string(),
                "start bridge".to_string(),
                "Run zrox-spotify-bridge.exe next to the game to link Spotify.".to_string(),
            )
        } else if !st.spotify.connected {
            (
                "Spotify: Not Linked".to_string(),
                "login needed".to_string(),
                if st.spotify.error.is_empty() {
                    "Run zrox-spotify-bridge --login to authorize Spotify.".to_string()
                } else {
                    st.spotify.error.clone()
                },
            )
        } else {
            let np = st.spotify.now_playing_text();
            let label = if np.is_empty() {
                "Nothing Playing".to_string()
            } else {
                np
            };
            let detail = if st.spotify.playing { "PLAYING" } else { "PAUSED" }.to_string();
            let desc = if !st.spotify.error.is_empty() {
                st.spotify.error.clone()
            } else if !st.spotify.device.is_empty() {
                format!("Device: {}", st.spotify.device)
            } else {
                "Connected to Spotify.".to_string()
            };
            (label, detail, desc)
        };

        let vol = if st.bridge_seen { st.spotify.volume } else { st.volume };
        let pl_count = st.spotify.playlists.len();

        Page::new(
            PAGE_MAIN,
            "Spotify Radio",
            vec![
                Row::action(status_label)
                    .detail(status_detail)
                    .description(status_desc),
                Row::action(if st.spotify.playing { "Pause" } else { "Play" })
                    .detail("Ctrl+Shift+Space")
                    .description("Toggle Spotify playback."),
                Row::action("Next Track")
                    .detail("Ctrl+Right")
                    .description("Skip to the next track."),
                Row::action("Previous Track")
                    .detail("Ctrl+Left")
                    .description("Go back to the previous track."),
                Row::submenu("Playlists")
                    .detail(format!("{pl_count}"))
                    .description("Pick one of your Spotify playlists to play on the radio."),
                Row::submenu("Volume")
                    .detail(format!("{vol}%"))
                    .description("Adjust Spotify playback volume."),
                Row::submenu("Radio Mode")
                    .detail(st.mode.label())
                    .description("Choose when the car radio triggers Spotify."),
                Row::toggle("Auto-Pause on Foot", st.auto_pause_on_foot)
                    .description("Pause Spotify automatically when you exit a vehicle."),
                Row::toggle("Now Playing Toasts", st.toasts)
                    .description("Show a notification when the Spotify track changes."),
                Row::action("Refresh Now")
                    .description("Ask the Spotify bridge to sync playback and playlists."),
            ],
        )
    }

    fn playlists_page(&self) -> Page {
        let st = self.shared.borrow();
        let rows: Vec<Row> = if st.spotify.playlists.is_empty() {
            vec![Row::action("No playlists synced yet")
                .description("Make sure zrox-spotify-bridge is running and logged in.")]
        } else {
            st.spotify
                .playlists
                .iter()
                .map(|p| Row::action(p.name.clone()).description("Play this playlist on Spotify."))
                .collect()
        };
        Page::new(PAGE_PLAYLISTS, "Spotify Playlists", rows)
    }

    fn volume_page(&self) -> Page {
        let st = self.shared.borrow();
        let cur = if st.bridge_seen { st.spotify.volume } else { st.volume };
        let rows: Vec<Row> = VOLUME_PRESETS
            .iter()
            .map(|&v| {
                let label = if v == 0 {
                    "Mute (0%)".to_string()
                } else {
                    format!("{v}%")
                };
                Row::action(label)
                    .detail(if cur == v { "current" } else { "" })
                    .description("Set Spotify volume.")
            })
            .collect();
        Page::new(PAGE_VOLUME, "Spotify Volume", rows)
    }

    fn mode_page(&self, g: &Game<'_>) -> Page {
        let st = self.shared.borrow();
        let cur_station = audio::player_radio_station(g)
            .map(|s| format!("0x{:08X}", s.hash()))
            .unwrap_or_else(|| "none".to_string());
        let bound_detail = if st.station_hash == 0 {
            "not set".to_string()
        } else {
            format!("0x{:08X}", st.station_hash)
        };
        let mark = |m: RadioMode| if st.mode == m { "active" } else { "" };

        Page::new(
            PAGE_MODE,
            "Radio Trigger Mode",
            vec![
                Row::action(RadioMode::RadioOff.label())
                    .detail(mark(RadioMode::RadioOff))
                    .description("Play Spotify in cars when the radio wheel is set to OFF (no game music overlap)."),
                Row::action(RadioMode::DedicatedStation.label())
                    .detail(mark(RadioMode::DedicatedStation))
                    .description("Play Spotify when tuned to your bound station hash."),
                Row::action(RadioMode::AlwaysInVehicle.label())
                    .detail(mark(RadioMode::AlwaysInVehicle))
                    .description("Play Spotify in any vehicle regardless of station."),
                Row::action(RadioMode::AlwaysOn.label())
                    .detail(mark(RadioMode::AlwaysOn))
                    .description("Headphones mode: play Spotify in vehicles and on foot."),
                Row::action(RadioMode::Manual.label())
                    .detail(mark(RadioMode::Manual))
                    .description("Never auto-play/pause; control Spotify manually."),
                Row::action("Bind Current Station")
                    .detail(format!("now {cur_station} / bound {bound_detail}"))
                    .description("Tune to any car station, then select this to bind Spotify to it."),
            ],
        )
    }
}

fn refresh_rows(menu: &mut Menu, page: Page) {
    if let Some(cur) = menu.page_mut() {
        cur.set_rows(page.rows);
    }
}

impl MenuHandler for SpotifyMenu {
    fn open(&mut self, g: &Game<'_>) -> Result<Page> {
        self.shared.borrow_mut().poll_bridge_state(g);
        Ok(self.main_page())
    }

    fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()> {
        match event {
            Event::Selected { page: PAGE_MAIN, row: ROW_STATUS } => {
                let offline_msg = self.shared.borrow_mut().check_bridge_ready(g);
                if let Some(msg) = offline_msg {
                    beep(g, false);
                    let _ = g.notify(&msg);
                } else {
                    beep(g, true);
                    let np = self.shared.borrow().spotify.now_playing_text();
                    if !np.is_empty() {
                        let _ = g.notify(&format!("Spotify: {np}"));
                    }
                }
                refresh_rows(menu, self.main_page());
            }
            Event::Selected { page: PAGE_MAIN, row: ROW_PLAY_PAUSE } => {
                let res = {
                    let mut st = self.shared.borrow_mut();
                    if let Some(msg) = st.check_bridge_ready(g) {
                        Err(msg)
                    } else {
                        Ok(st.toggle_play_pause(g)?)
                    }
                };
                match res {
                    Ok(playing) => {
                        beep(g, true);
                        let _ = g.notify(if playing { "Spotify: Playing" } else { "Spotify: Paused" });
                    }
                    Err(msg) => {
                        beep(g, false);
                        let _ = g.notify(&msg);
                    }
                }
                refresh_rows(menu, self.main_page());
            }
            Event::Selected { page: PAGE_MAIN, row: ROW_NEXT } => {
                let offline_msg = {
                    let mut st = self.shared.borrow_mut();
                    if let Some(msg) = st.check_bridge_ready(g) {
                        Some(msg)
                    } else {
                        st.send_cmd(g, "next")?;
                        None
                    }
                };
                if let Some(msg) = offline_msg {
                    beep(g, false);
                    let _ = g.notify(&msg);
                } else {
                    beep(g, true);
                    let _ = g.notify("Spotify: Next track");
                }
            }
            Event::Selected { page: PAGE_MAIN, row: ROW_PREV } => {
                let offline_msg = {
                    let mut st = self.shared.borrow_mut();
                    if let Some(msg) = st.check_bridge_ready(g) {
                        Some(msg)
                    } else {
                        st.send_cmd(g, "prev")?;
                        None
                    }
                };
                if let Some(msg) = offline_msg {
                    beep(g, false);
                    let _ = g.notify(&msg);
                } else {
                    beep(g, true);
                    let _ = g.notify("Spotify: Previous track");
                }
            }
            Event::Selected { page: PAGE_MAIN, row: ROW_PLAYLISTS } => {
                self.shared.borrow_mut().poll_bridge_state(g);
                menu.push(self.playlists_page());
            }
            Event::Selected { page: PAGE_MAIN, row: ROW_VOLUME } => {
                menu.push(self.volume_page());
            }
            Event::Selected { page: PAGE_MAIN, row: ROW_MODE } => {
                menu.push(self.mode_page(g));
            }
            Event::Toggled { page: PAGE_MAIN, row: ROW_AUTO_PAUSE, on } => {
                let mut st = self.shared.borrow_mut();
                st.auto_pause_on_foot = on;
                st.save_settings(g);
                beep(g, true);
            }
            Event::Toggled { page: PAGE_MAIN, row: ROW_TOASTS, on } => {
                let mut st = self.shared.borrow_mut();
                st.toasts = on;
                st.save_settings(g);
                beep(g, true);
            }
            Event::Selected { page: PAGE_MAIN, row: ROW_SYNC } => {
                let offline_msg = {
                    let mut st = self.shared.borrow_mut();
                    let _ = st.send_cmd(g, "sync");
                    st.check_bridge_ready(g)
                };
                if let Some(msg) = offline_msg {
                    beep(g, false);
                    let _ = g.notify(&msg);
                } else {
                    beep(g, true);
                    let _ = g.notify("Spotify: Synced");
                }
                refresh_rows(menu, self.main_page());
            }
            Event::Selected { page: PAGE_PLAYLISTS, row } => {
                let pl = self.shared.borrow().spotify.playlists.get(row).cloned();
                if let Some(pl) = pl {
                    let mut st = self.shared.borrow_mut();
                    if let Some(msg) = st.check_bridge_ready(g) {
                        beep(g, false);
                        let _ = g.notify(&msg);
                    } else {
                        st.user_paused = false;
                        st.send_cmd(g, &format!("playlist {}", pl.uri))?;
                        st.spotify.playing = true;
                        beep(g, true);
                        let _ = g.notify(&format!("Spotify Playlist: {}", pl.name));
                    }
                } else {
                    let msg = self
                        .shared
                        .borrow_mut()
                        .check_bridge_ready(g)
                        .unwrap_or_else(|| "No playlists synced yet — try Refresh Now".to_string());
                    beep(g, false);
                    let _ = g.notify(&msg);
                }
            }
            Event::Selected { page: PAGE_VOLUME, row } => {
                if let Some(&v) = VOLUME_PRESETS.get(row) {
                    let offline_msg = {
                        let mut st = self.shared.borrow_mut();
                        let msg = st.check_bridge_ready(g);
                        st.set_volume(g, v)?;
                        msg
                    };
                    if offline_msg.is_some() {
                        beep(g, false);
                        let _ = g.notify(&format!("Spotify Volume: {v}% (bridge offline)"));
                    } else {
                        beep(g, true);
                        let _ = g.notify(&format!("Spotify Volume: {v}%"));
                    }
                    refresh_rows(menu, self.volume_page());
                }
            }
            Event::Selected { page: PAGE_MODE, row } => {
                let modes = [
                    RadioMode::RadioOff,
                    RadioMode::DedicatedStation,
                    RadioMode::AlwaysInVehicle,
                    RadioMode::AlwaysOn,
                    RadioMode::Manual,
                ];
                if let Some(&m) = modes.get(row) {
                    {
                        let mut st = self.shared.borrow_mut();
                        st.mode = m;
                        st.save_settings(g);
                        st.poll_radio(g);
                    }
                    beep(g, true);
                    let _ = g.notify(&format!("Spotify Mode: {}", m.label()));
                    refresh_rows(menu, self.mode_page(g));
                } else if row == 5 {
                    if let Some(station) = audio::player_radio_station(g) {
                        {
                            let mut st = self.shared.borrow_mut();
                            st.station_hash = station.hash();
                            st.mode = RadioMode::DedicatedStation;
                            st.save_settings(g);
                            st.poll_radio(g);
                        }
                        beep(g, true);
                        let _ = g.notify(&format!(
                            "Spotify bound to station 0x{:08X}",
                            station.hash()
                        ));
                        refresh_rows(menu, self.mode_page(g));
                    } else {
                        beep(g, false);
                        let _ = g.notify("Get in a vehicle and tune to a station first");
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}
