//! Line-oriented IPC protocol shared between `zrox-spotify-radio` (in-game DLL) and
//! `zrox-spotify-bridge` (companion process).
//!
//! Files live in `<game folder>/mods/zrox-spotify-radio/`:
//! * `cmd.txt` — written atomically by the mod when sending a playback command.
//! * `game_state.txt` — written atomically by the mod when vehicle / radio state changes.
//! * `state.txt` — written atomically by the bridge with live Spotify playback & playlists.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

pub const CMD_FILE: &str = "cmd.txt";
pub const GAME_STATE_FILE: &str = "game_state.txt";
pub const STATE_FILE: &str = "state.txt";

/// How the in-game radio triggers Spotify playback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RadioMode {
    /// Play Spotify in a vehicle whenever the game's radio wheel is set to OFF
    /// (zero overlapping game audio). Switching to any GTA station pauses Spotify.
    RadioOff,
    /// Play Spotify in a vehicle when tuned to a specific user-chosen station hash.
    DedicatedStation,
    /// Play Spotify whenever the player is inside any vehicle.
    AlwaysInVehicle,
    /// Headphones mode: keep Spotify playing both in vehicles and on foot.
    AlwaysOn,
    /// No automatic play/pause on vehicle/radio transitions; manual controls only.
    Manual,
}

impl RadioMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RadioOff => "off",
            Self::DedicatedStation => "station",
            Self::AlwaysInVehicle => "vehicle",
            Self::AlwaysOn => "always",
            Self::Manual => "manual",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::RadioOff => "Radio OFF = Spotify",
            Self::DedicatedStation => "Dedicated Station",
            Self::AlwaysInVehicle => "Any Vehicle",
            Self::AlwaysOn => "Always On (Headphones)",
            Self::Manual => "Manual Only",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "radio_off" | "radiooff" => Some(Self::RadioOff),
            "station" | "dedicated" | "dedicated_station" => Some(Self::DedicatedStation),
            "vehicle" | "any_vehicle" | "always_in_vehicle" => Some(Self::AlwaysInVehicle),
            "always" | "always_on" | "headphones" => Some(Self::AlwaysOn),
            "manual" => Some(Self::Manual),
            _ => None,
        }
    }
}

/// A Spotify playlist entry reported by the bridge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistItem {
    pub uri: String,
    pub name: String,
}

/// Live Spotify state written by the bridge into `state.txt`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpotifyState {
    pub seq: u64,
    pub connected: bool,
    pub playing: bool,
    pub track: String,
    pub artist: String,
    pub album: String,
    pub device: String,
    pub volume: u8,
    pub progress_ms: u64,
    pub duration_ms: u64,
    pub error: String,
    pub playlists: Vec<PlaylistItem>,
}

impl SpotifyState {
    /// Parses the contents of `state.txt`. Unknown lines are ignored.
    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for raw_line in text.lines() {
            let line = raw_line.trim_end_matches('\r');
            let Some((k, v)) = line.split_once('=') else { continue };
            match k.trim() {
                "seq" => s.seq = v.trim().parse().unwrap_or(0),
                "connected" => s.connected = matches!(v.trim(), "1" | "true" | "yes"),
                "playing" => s.playing = matches!(v.trim(), "1" | "true" | "yes"),
                "track" => s.track = sanitize_line(v),
                "artist" => s.artist = sanitize_line(v),
                "album" => s.album = sanitize_line(v),
                "device" => s.device = sanitize_line(v),
                "volume" => s.volume = v.trim().parse::<u8>().unwrap_or(0).min(100),
                "progress_ms" => s.progress_ms = v.trim().parse().unwrap_or(0),
                "duration_ms" => s.duration_ms = v.trim().parse().unwrap_or(0),
                "error" => s.error = sanitize_line(v),
                "playlist" => {
                    if let Some((uri, name)) = v.split_once('\t') {
                        let uri = uri.trim();
                        let name = sanitize_line(name);
                        if !uri.is_empty() && !name.is_empty() {
                            s.playlists.push(PlaylistItem {
                                uri: uri.to_string(),
                                name,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        s
    }

    /// Formats a concise "Track - Artist" summary (or empty if no track).
    pub fn now_playing_text(&self) -> String {
        if self.track.is_empty() {
            String::new()
        } else if self.artist.is_empty() {
            self.track.clone()
        } else {
            format!("{} - {}", self.track, self.artist)
        }
    }
}

/// Formats `cmd.txt` for the bridge.
pub fn format_command(seq: u64, cmd: &str) -> String {
    format!("seq={seq}\ncmd={}\n", sanitize_line(cmd))
}

/// Formats `game_state.txt` for the bridge.
pub fn format_game_state(in_vehicle: bool, radio_active: bool, station_hash: u32, mode: RadioMode) -> String {
    format!(
        "in_vehicle={in_vehicle}\nradio_active={radio_active}\nstation_hash=0x{station_hash:08X}\nmode={}\n",
        mode.as_str()
    )
}

fn sanitize_line(s: &str) -> String {
    s.chars()
        .filter(|&c| c != '\n' && c != '\r')
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_state_and_playlists() {
        let raw = "\
seq=42\n\
connected=true\n\
playing=true\n\
track=Blinding Lights\n\
artist=The Weeknd\n\
album=After Hours\n\
device=Desktop\n\
volume=75\n\
progress_ms=12000\n\
duration_ms=200000\n\
error=\n\
playlist=spotify:playlist:123\tVice City Synthwave\n\
playlist=spotify:playlist:456\tDriving Mix\n";
        let st = SpotifyState::parse(raw);
        assert_eq!(st.seq, 42);
        assert!(st.connected);
        assert!(st.playing);
        assert_eq!(st.track, "Blinding Lights");
        assert_eq!(st.artist, "The Weeknd");
        assert_eq!(st.volume, 75);
        assert_eq!(st.now_playing_text(), "Blinding Lights - The Weeknd");
        assert_eq!(st.playlists.len(), 2);
        assert_eq!(st.playlists[0].uri, "spotify:playlist:123");
        assert_eq!(st.playlists[0].name, "Vice City Synthwave");
    }

    #[test]
    fn formats_command_and_game_state() {
        assert_eq!(format_command(7, "next"), "seq=7\ncmd=next\n");
        assert_eq!(
            format_game_state(true, true, 0x077E_9145, RadioMode::RadioOff),
            "in_vehicle=true\nradio_active=true\nstation_hash=0x077E9145\nmode=off\n"
        );
    }

    #[test]
    fn radio_mode_roundtrip() {
        for m in [
            RadioMode::RadioOff,
            RadioMode::DedicatedStation,
            RadioMode::AlwaysInVehicle,
            RadioMode::AlwaysOn,
            RadioMode::Manual,
        ] {
            assert_eq!(RadioMode::parse(m.as_str()), Some(m));
        }
        assert_eq!(RadioMode::parse("radio_off"), Some(RadioMode::RadioOff));
        assert_eq!(RadioMode::parse("dedicated_station"), Some(RadioMode::DedicatedStation));
        assert_eq!(RadioMode::parse("any_vehicle"), Some(RadioMode::AlwaysInVehicle));
        assert_eq!(RadioMode::parse("always_on"), Some(RadioMode::AlwaysOn));
        assert_eq!(RadioMode::parse("manual"), Some(RadioMode::Manual));
    }
}
