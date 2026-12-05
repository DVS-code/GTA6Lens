//! Companion bridge for the `zrox-spotify-radio` Z-ROX mod.
//!
//! Links your Spotify account via OAuth 2.0 PKCE, watches `<game>/mods/zrox-spotify-radio/cmd.txt`
//! for commands from the in-game car radio, and publishes live playback + playlists to
//! `<game>/mods/zrox-spotify-radio/state.txt`.

mod auth;
mod protocol;
mod spotify;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::auth::TokenStore;
use crate::protocol::{parse_command, write_atomic, BridgeState, CMD_FILE, MOD_DIR_NAME, STATE_FILE};
use crate::spotify::SpotifyClient;

const CONFIG_FILE: &str = "spotify-bridge.toml";
const TOKENS_FILE: &str = "spotify-tokens.toml";
const DEFAULT_PORT: u16 = 8888;
const CMD_POLL_INTERVAL: Duration = Duration::from_millis(150);
const STATE_POLL_INTERVAL: Duration = Duration::from_secs(2);
const PLAYLIST_POLL_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct BridgeConfig {
    #[serde(default)]
    client_id: String,
    #[serde(default)]
    game_dir: String,
    #[serde(default)]
    port: Option<u16>,
}

struct Cli {
    client_id: Option<String>,
    game_dir: Option<PathBuf>,
    port: Option<u16>,
    force_login: bool,
    status_only: bool,
}

fn main() {
    if let Err(e) = run() {
        eprintln!("zrox-spotify-bridge: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let cli = parse_args()?;
    let exe_dir = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    let cfg_path = exe_dir.join(CONFIG_FILE);
    let token_path = exe_dir.join(TOKENS_FILE);

    let mut cfg: BridgeConfig = fs::read_to_string(&cfg_path)
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default();

    if let Some(id) = cli.client_id {
        cfg.client_id = id;
    }
    if let Some(dir) = cli.game_dir {
        cfg.game_dir = dir.to_string_lossy().into_owned();
    }
    if let Some(port) = cli.port {
        cfg.port = Some(port);
    }

    let port = cfg.port.unwrap_or(DEFAULT_PORT);

    if cfg.client_id.trim().is_empty() {
        return Err(format!(
            "missing Spotify Client ID.\n\
             1. Create a free app at https://developer.spotify.com/dashboard\n\
             2. Add Redirect URI: http://127.0.0.1:{port}/callback\n\
             3. Run: zrox-spotify-bridge --client-id <YOUR_CLIENT_ID> --game-dir <GAME_FOLDER>"
        ));
    }

    let game_dir = if !cfg.game_dir.trim().is_empty() {
        PathBuf::from(&cfg.game_dir)
    } else {
        detect_game_dir(&exe_dir)
    };
    cfg.game_dir = game_dir.to_string_lossy().into_owned();

    // Persist config so subsequent runs can just double-click the exe.
    if let Ok(text) = toml::to_string_pretty(&cfg) {
        let _ = fs::write(&cfg_path, text);
    }

    let mod_dir = game_dir.join("mods").join(MOD_DIR_NAME);
    fs::create_dir_all(&mod_dir)
        .map_err(|e| format!("create mod folder {}: {e}", mod_dir.display()))?;
    let cmd_path = mod_dir.join(CMD_FILE);
    let state_path = mod_dir.join(STATE_FILE);

    let tokens = match TokenStore::load(&token_path) {
        Some(t) if !cli.force_login && t.client_id == cfg.client_id && !t.refresh_token.is_empty() => t,
        _ => {
            // Publish "not linked" state so the in-game menu shows a helpful prompt while logging in.
            let pending = BridgeState {
                seq: 1,
                connected: false,
                error: "Complete Spotify login in your browser".to_string(),
                ..Default::default()
            };
            let _ = write_atomic(&state_path, pending.serialize().as_bytes());

            let fresh = auth::login_pkce(&cfg.client_id, port)?;
            fresh.save(&token_path)?;
            fresh
        }
    };

    let mut client = SpotifyClient::new(tokens, token_path);

    if cli.status_only {
        match client.get_playback()? {
            Some(pb) => {
                println!(
                    "{} | {} - {} | {}% | {}",
                    if pb.playing { "Playing" } else { "Paused" },
                    pb.track,
                    pb.artist,
                    pb.volume,
                    pb.device
                );
            }
            None => println!("No active Spotify playback."),
        }
        return Ok(());
    }

    println!("Z-ROX Spotify Radio bridge running.");
    println!("Watching: {}", mod_dir.display());
    println!("Press Ctrl+C to stop.\n");

    let mut last_cmd_seq = fs::read_to_string(&cmd_path)
        .ok()
        .and_then(|t| parse_command(&t))
        .map_or(0, |c| c.seq);

    let mut state = BridgeState {
        seq: 1,
        connected: true,
        ..Default::default()
    };

    if let Ok(playlists) = client.get_playlists(25) {
        println!("Loaded {} Spotify playlists.", playlists.len());
        state.playlists = playlists;
    }
    refresh_playback(&mut client, &mut state);
    let _ = write_atomic(&state_path, state.serialize().as_bytes());

    let mut last_state_poll = Instant::now();
    let mut last_playlist_poll = Instant::now();

    loop {
        let mut force_refresh = false;

        if let Ok(text) = fs::read_to_string(&cmd_path) {
            if let Some(mc) = parse_command(&text) {
                if mc.seq != last_cmd_seq {
                    last_cmd_seq = mc.seq;
                    println!("[cmd #{}] {}", mc.seq, mc.cmd);
                    match execute_command(&mut client, &mc.cmd, &mut state) {
                        Ok(()) => state.error.clear(),
                        Err(e) => {
                            eprintln!("  -> error: {e}");
                            state.error = e;
                        }
                    }
                    force_refresh = true;
                }
            }
        }

        if last_playlist_poll.elapsed() >= PLAYLIST_POLL_INTERVAL {
            if let Ok(playlists) = client.get_playlists(25) {
                state.playlists = playlists;
            }
            last_playlist_poll = Instant::now();
        }

        if force_refresh || last_state_poll.elapsed() >= STATE_POLL_INTERVAL {
            refresh_playback(&mut client, &mut state);
            state.seq = state.seq.wrapping_add(1).max(1);
            if let Err(e) = write_atomic(&state_path, state.serialize().as_bytes()) {
                eprintln!("failed to write {}: {e}", state_path.display());
            }
            last_state_poll = Instant::now();
        }

        thread::sleep(CMD_POLL_INTERVAL);
    }
}

fn execute_command(client: &mut SpotifyClient, raw: &str, state: &mut BridgeState) -> Result<(), String> {
    let mut parts = raw.splitn(2, ' ');
    let verb = parts.next().unwrap_or("").trim();
    let arg = parts.next().unwrap_or("").trim();

    match verb {
        "play" => client.play(),
        "pause" => client.pause(),
        "toggle" => {
            if state.playing {
                client.pause()
            } else {
                client.play()
            }
        }
        "next" => client.next(),
        "prev" | "previous" => client.previous(),
        "volume" => {
            let v: u8 = arg
                .parse()
                .map_err(|_| format!("invalid volume '{arg}'"))?;
            client.set_volume(v.min(100))
        }
        "playlist" => {
            if arg.is_empty() {
                return Err("missing playlist URI".to_string());
            }
            client.play_context(arg)
        }
        "sync" => {
            if let Ok(playlists) = client.get_playlists(25) {
                state.playlists = playlists;
            }
            Ok(())
        }
        other => Err(format!("unknown command '{other}'")),
    }
}

fn refresh_playback(client: &mut SpotifyClient, state: &mut BridgeState) {
    match client.get_playback() {
        Ok(Some(pb)) => {
            state.connected = true;
            state.playing = pb.playing;
            state.track = pb.track;
            state.artist = pb.artist;
            state.album = pb.album;
            state.device = pb.device;
            state.volume = pb.volume;
            state.progress_ms = pb.progress_ms;
            state.duration_ms = pb.duration_ms;
            if state.error.starts_with("Spotify API") || state.error.starts_with("No active") {
                state.error.clear();
            }
        }
        Ok(None) => {
            state.connected = true;
            state.playing = false;
        }
        Err(e) => {
            state.error = e;
        }
    }
}

fn detect_game_dir(exe_dir: &Path) -> PathBuf {
    if exe_dir.join("mods").is_dir() {
        return exe_dir.to_path_buf();
    }
    if exe_dir.file_name().and_then(|n| n.to_str()) == Some("mods") {
        if let Some(parent) = exe_dir.parent() {
            return parent.to_path_buf();
        }
    }
    env::current_dir().unwrap_or_else(|_| exe_dir.to_path_buf())
}

fn parse_args() -> Result<Cli, String> {
    let mut cli = Cli {
        client_id: None,
        game_dir: None,
        port: None,
        force_login: false,
        status_only: false,
    };
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                std::process::exit(0);
            }
            "--client-id" => {
                cli.client_id = Some(
                    args.next()
                        .ok_or_else(|| "--client-id requires a value".to_string())?,
                );
            }
            "--game-dir" => {
                cli.game_dir = Some(PathBuf::from(
                    args.next()
                        .ok_or_else(|| "--game-dir requires a path".to_string())?,
                ));
            }
            "--port" => {
                let p = args
                    .next()
                    .ok_or_else(|| "--port requires a number".to_string())?
                    .parse::<u16>()
                    .map_err(|_| "--port must be 1..65535".to_string())?;
                cli.port = Some(p);
            }
            "--login" => cli.force_login = true,
            "--status" => cli.status_only = true,
            other => return Err(format!("unknown argument '{other}' (try --help)")),
        }
    }
    Ok(cli)
}

fn print_help() {
    println!(
        "zrox-spotify-bridge — Spotify companion for the Z-ROX Spotify Radio mod\n\n\
         USAGE:\n\
           zrox-spotify-bridge [OPTIONS]\n\n\
         OPTIONS:\n\
           --client-id <ID>     Spotify Developer App Client ID (saved to spotify-bridge.toml)\n\
           --game-dir <PATH>    GTA VI game folder containing mods/ (auto-detected if omitted)\n\
           --port <PORT>        Local OAuth callback port (default: {DEFAULT_PORT})\n\
           --login              Re-run browser Spotify OAuth login\n\
           --status             Print current Spotify playback and exit\n\
           -h, --help           Show this help"
    );
}
