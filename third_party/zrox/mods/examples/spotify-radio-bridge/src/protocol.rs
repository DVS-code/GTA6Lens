//! IPC file helpers shared with the in-game `zrox-spotify-radio` mod.

use std::fs;
use std::path::Path;

pub const MOD_DIR_NAME: &str = "zrox-spotify-radio";
pub const CMD_FILE: &str = "cmd.txt";
pub const STATE_FILE: &str = "state.txt";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModCommand {
    pub seq: u64,
    pub cmd: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistEntry {
    pub uri: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BridgeState {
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
    pub playlists: Vec<PlaylistEntry>,
}

impl BridgeState {
    pub fn serialize(&self) -> String {
        let mut out = String::with_capacity(512);
        out.push_str(&format!("seq={}\n", self.seq));
        out.push_str(&format!("connected={}\n", self.connected));
        out.push_str(&format!("playing={}\n", self.playing));
        out.push_str(&format!("track={}\n", clean(&self.track)));
        out.push_str(&format!("artist={}\n", clean(&self.artist)));
        out.push_str(&format!("album={}\n", clean(&self.album)));
        out.push_str(&format!("device={}\n", clean(&self.device)));
        out.push_str(&format!("volume={}\n", self.volume.min(100)));
        out.push_str(&format!("progress_ms={}\n", self.progress_ms));
        out.push_str(&format!("duration_ms={}\n", self.duration_ms));
        out.push_str(&format!("error={}\n", clean(&self.error)));
        for pl in &self.playlists {
            out.push_str(&format!("playlist={}\t{}\n", clean(&pl.uri), clean(&pl.name)));
        }
        out
    }
}

/// Parses `cmd.txt` written by the in-game mod.
pub fn parse_command(text: &str) -> Option<ModCommand> {
    let mut seq = 0u64;
    let mut cmd = String::new();
    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        let Some((k, v)) = line.split_once('=') else { continue };
        match k.trim() {
            "seq" => seq = v.trim().parse().unwrap_or(0),
            "cmd" => cmd = v.trim().to_string(),
            _ => {}
        }
    }
    if seq == 0 || cmd.is_empty() {
        None
    } else {
        Some(ModCommand { seq, cmd })
    }
}

/// Atomically writes `data` to `path` via `<path>.tmp` so the in-game mod never reads a partial
/// file.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, data)?;
    if fs::rename(&tmp, path).is_err() {
        // On Windows, `fs::rename` fails if the destination exists; fall back to remove + rename
        // or direct write.
        let _ = fs::remove_file(path);
        if fs::rename(&tmp, path).is_err() {
            let _ = fs::remove_file(&tmp);
            fs::write(path, data)?;
        }
    }
    Ok(())
}

fn clean(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\n' | '\r' | '\t' => ' ',
            other => other,
        })
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_command() {
        let cmd = parse_command("seq=12\ncmd=volume 80\n").unwrap();
        assert_eq!(cmd.seq, 12);
        assert_eq!(cmd.cmd, "volume 80");
        assert!(parse_command("seq=0\ncmd=play\n").is_none());
    }

    #[test]
    fn serializes_state_cleanly() {
        let s = BridgeState {
            seq: 3,
            connected: true,
            playing: true,
            track: "Nightcall\nRemix".into(),
            artist: "Kavinsky".into(),
            volume: 65,
            playlists: vec![PlaylistEntry {
                uri: "spotify:playlist:abc".into(),
                name: "Outrun\tDrive".into(),
            }],
            ..Default::default()
        };
        let text = s.serialize();
        assert!(text.contains("track=Nightcall Remix\n"));
        assert!(text.contains("playlist=spotify:playlist:abc\tOutrun Drive\n"));
    }
}
