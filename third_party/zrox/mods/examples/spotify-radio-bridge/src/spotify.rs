//! Spotify Web API client backed by the system `curl` binary.
//!
//! Authorization headers are passed via `curl -K -` on stdin so the OAuth bearer token is never
//! exposed in process command-line arguments.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde::Deserialize;

use crate::auth::{self, TokenStore};
use crate::protocol::PlaylistEntry;

const API_BASE: &str = "https://api.spotify.com/v1";

pub struct SpotifyClient {
    tokens: TokenStore,
    token_path: PathBuf,
}

#[derive(Clone, Debug, Default)]
pub struct PlaybackInfo {
    pub playing: bool,
    pub track: String,
    pub artist: String,
    pub album: String,
    pub device: String,
    pub volume: u8,
    pub progress_ms: u64,
    pub duration_ms: u64,
}

struct HttpResponse {
    status: u16,
    body: String,
}

#[derive(Deserialize)]
struct PlayerJson {
    #[serde(default)]
    is_playing: bool,
    #[serde(default)]
    progress_ms: Option<u64>,
    #[serde(default)]
    device: Option<DeviceJson>,
    #[serde(default)]
    item: Option<TrackJson>,
}

#[derive(Deserialize)]
struct DeviceJson {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    is_active: bool,
    #[serde(default)]
    volume_percent: Option<u8>,
}

#[derive(Deserialize)]
struct DevicesJson {
    #[serde(default)]
    devices: Vec<DeviceJson>,
}

#[derive(Deserialize)]
struct TrackJson {
    #[serde(default)]
    name: String,
    #[serde(default)]
    duration_ms: Option<u64>,
    #[serde(default)]
    artists: Vec<ArtistJson>,
    #[serde(default)]
    album: Option<AlbumJson>,
}

#[derive(Deserialize)]
struct ArtistJson {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct AlbumJson {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct PlaylistsJson {
    #[serde(default)]
    items: Vec<PlaylistJson>,
}

#[derive(Deserialize)]
struct PlaylistJson {
    #[serde(default)]
    uri: String,
    #[serde(default)]
    name: String,
}

impl SpotifyClient {
    pub fn new(tokens: TokenStore, token_path: PathBuf) -> Self {
        Self { tokens, token_path }
    }

    fn ensure_token(&mut self) -> Result<(), String> {
        if self.tokens.is_expired() {
            auth::refresh_tokens(&mut self.tokens)?;
            let _ = self.tokens.save(&self.token_path);
        }
        Ok(())
    }

    fn request(&mut self, method: &str, path: &str, json_body: Option<&str>) -> Result<HttpResponse, String> {
        self.ensure_token()?;
        let resp = self.request_once(method, path, json_body)?;
        if resp.status == 401 {
            auth::refresh_tokens(&mut self.tokens)?;
            let _ = self.tokens.save(&self.token_path);
            return self.request_once(method, path, json_body);
        }
        Ok(resp)
    }

    fn request_once(&self, method: &str, path: &str, json_body: Option<&str>) -> Result<HttpResponse, String> {
        let url = format!("{API_BASE}{path}");
        let mut config = format!(
            "url = \"{}\"\nrequest = \"{method}\"\nheader = \"Authorization: Bearer {}\"\n",
            escape_curl_config(&url),
            escape_curl_config(&self.tokens.access_token),
        );
        if let Some(body) = json_body {
            config.push_str("header = \"Content-Type: application/json\"\n");
            config.push_str(&format!("data-raw = \"{}\"\n", escape_curl_config(body)));
        } else if matches!(method, "PUT" | "POST") {
            // Spotify rejects PUT/POST with no Content-Length on some endpoints.
            config.push_str("header = \"Content-Length: 0\"\n");
        }

        let mut child = Command::new("curl")
            .args([
                "-sS",
                "--connect-timeout",
                "8",
                "--max-time",
                "15",
                "-K",
                "-",
                "-w",
                "\n%{http_code}",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("spawn curl: {e}"))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(config.as_bytes())
                .map_err(|e| format!("write curl config: {e}"))?;
        }

        let output = child
            .wait_with_output()
            .map_err(|e| format!("wait curl: {e}"))?;
        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            return Err(format!("curl {method} {path}: {}", err.trim()));
        }

        let text = String::from_utf8_lossy(&output.stdout);
        let (body, code_str) = text
            .rsplit_once('\n')
            .ok_or_else(|| "unexpected curl output".to_string())?;
        let status = code_str.trim().parse::<u16>().unwrap_or(0);
        Ok(HttpResponse {
            status,
            body: body.to_string(),
        })
    }

    pub fn get_playback(&mut self) -> Result<Option<PlaybackInfo>, String> {
        let resp = self.request("GET", "/me/player", None)?;
        if resp.status == 204 || resp.body.trim().is_empty() {
            return Ok(None);
        }
        if resp.status != 200 {
            return Err(format_api_error(resp.status, &resp.body));
        }
        let parsed: PlayerJson =
            serde_json::from_str(&resp.body).map_err(|e| format!("parse player JSON: {e}"))?;
        let (track, artist, album, duration_ms) = match parsed.item {
            Some(item) => {
                let artists = item
                    .artists
                    .into_iter()
                    .map(|a| a.name)
                    .filter(|n| !n.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ");
                let album = item.album.map_or_else(String::new, |a| a.name);
                (item.name, artists, album, item.duration_ms.unwrap_or(0))
            }
            None => (String::new(), String::new(), String::new(), 0),
        };
        let (device, volume) = match parsed.device {
            Some(d) => (d.name, d.volume_percent.unwrap_or(0).min(100)),
            None => (String::new(), 0),
        };
        Ok(Some(PlaybackInfo {
            playing: parsed.is_playing,
            track,
            artist,
            album,
            device,
            volume,
            progress_ms: parsed.progress_ms.unwrap_or(0),
            duration_ms,
        }))
    }

    pub fn get_playlists(&mut self, limit: u8) -> Result<Vec<PlaylistEntry>, String> {
        let path = format!("/me/playlists?limit={}", limit.clamp(1, 50));
        let resp = self.request("GET", &path, None)?;
        if resp.status != 200 {
            return Err(format_api_error(resp.status, &resp.body));
        }
        let parsed: PlaylistsJson =
            serde_json::from_str(&resp.body).map_err(|e| format!("parse playlists JSON: {e}"))?;
        Ok(parsed
            .items
            .into_iter()
            .filter(|p| !p.uri.is_empty() && !p.name.is_empty())
            .map(|p| PlaylistEntry {
                uri: p.uri,
                name: p.name,
            })
            .collect())
    }

    fn first_available_device_id(&mut self) -> Option<String> {
        let resp = self.request("GET", "/me/player/devices", None).ok()?;
        if resp.status != 200 {
            return None;
        }
        let parsed: DevicesJson = serde_json::from_str(&resp.body).ok()?;
        parsed
            .devices
            .iter()
            .find(|d| d.is_active)
            .or_else(|| parsed.devices.first())
            .and_then(|d| d.id.clone())
    }

    pub fn play(&mut self) -> Result<(), String> {
        self.play_with_body(None)
    }

    pub fn play_context(&mut self, uri: &str) -> Result<(), String> {
        let body = serde_json::json!({ "context_uri": uri }).to_string();
        self.play_with_body(Some(&body))
    }

    fn play_with_body(&mut self, body: Option<&str>) -> Result<(), String> {
        let resp = self.request("PUT", "/me/player/play", body)?;
        if resp.status == 404 {
            if let Some(id) = self.first_available_device_id() {
                let path = format!("/me/player/play?device_id={}", auth::url_encode(&id));
                let retry = self.request("PUT", &path, body)?;
                return check_action_status(retry);
            }
            return Err("Open Spotify on a device first".to_string());
        }
        check_action_status(resp)
    }

    pub fn pause(&mut self) -> Result<(), String> {
        let resp = self.request("PUT", "/me/player/pause", None)?;
        if resp.status == 404 {
            // Already no active device / nothing playing.
            return Ok(());
        }
        check_action_status(resp)
    }

    pub fn next(&mut self) -> Result<(), String> {
        let resp = self.request("POST", "/me/player/next", None)?;
        check_action_status(resp)
    }

    pub fn previous(&mut self) -> Result<(), String> {
        let resp = self.request("POST", "/me/player/previous", None)?;
        check_action_status(resp)
    }

    pub fn set_volume(&mut self, percent: u8) -> Result<(), String> {
        let path = format!("/me/player/volume?volume_percent={}", percent.min(100));
        let resp = self.request("PUT", &path, None)?;
        check_action_status(resp)
    }
}

fn check_action_status(resp: HttpResponse) -> Result<(), String> {
    if (200..300).contains(&resp.status) {
        Ok(())
    } else {
        Err(format_api_error(resp.status, &resp.body))
    }
}

fn format_api_error(status: u16, body: &str) -> String {
    match status {
        403 if body.contains("PREMIUM_REQUIRED") => {
            "Spotify Premium is required for playback control".to_string()
        }
        404 => "No active Spotify device (open Spotify first)".to_string(),
        429 => "Spotify rate limited; backing off".to_string(),
        _ => format!("Spotify API HTTP {status}"),
    }
}

fn escape_curl_config(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out
}
