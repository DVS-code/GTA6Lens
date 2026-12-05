//! Spotify OAuth 2.0 Authorization Code with PKCE (no client secret required).

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const SPOTIFY_AUTH_URL: &str = "https://accounts.spotify.com/authorize";
const SPOTIFY_TOKEN_URL: &str = "https://accounts.spotify.com/api/token";
const SCOPES: &str =
    "user-read-playback-state user-modify-playback-state user-read-currently-playing playlist-read-private playlist-read-collaborative";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TokenStore {
    pub client_id: String,
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: u64,
}

impl TokenStore {
    pub fn load(path: &Path) -> Option<Self> {
        let text = fs::read_to_string(path).ok()?;
        toml::from_str(&text).ok()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string_pretty(self).map_err(|e| format!("serialize tokens: {e}"))?;
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(path, text).map_err(|e| format!("write {}: {e}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    pub fn is_expired(&self) -> bool {
        now_secs() + 60 >= self.expires_at
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default = "default_expires")]
    expires_in: u64,
}

fn default_expires() -> u64 {
    3600
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Generates `(code_verifier, code_challenge, state)` for PKCE S256.
pub fn generate_pkce() -> Result<(String, String, String), String> {
    let mut verifier_bytes = [0u8; 48];
    let mut state_bytes = [0u8; 18];
    getrandom::getrandom(&mut verifier_bytes).map_err(|e| format!("random: {e}"))?;
    getrandom::getrandom(&mut state_bytes).map_err(|e| format!("random: {e}"))?;

    let verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = URL_SAFE_NO_PAD.encode(state_bytes);
    Ok((verifier, challenge, state))
}

/// Runs the interactive browser OAuth PKCE flow and returns a populated [`TokenStore`].
pub fn login_pkce(client_id: &str, port: u16) -> Result<TokenStore, String> {
    let (verifier, challenge, state) = generate_pkce()?;
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");

    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| format!("bind 127.0.0.1:{port}: {e} (is another instance running?)"))?;

    let auth_url = format!(
        "{SPOTIFY_AUTH_URL}?response_type=code&client_id={}&scope={}&redirect_uri={}&state={}&code_challenge_method=S256&code_challenge={}",
        url_encode(client_id),
        url_encode(SCOPES),
        url_encode(&redirect_uri),
        url_encode(&state),
        url_encode(&challenge),
    );

    println!("\n=== Spotify Login ===");
    println!("Opening your browser to link Spotify...");
    println!("If it does not open automatically, visit:\n\n  {auth_url}\n");
    println!("Waiting for Spotify callback on {redirect_uri} ...");
    open_browser(&auth_url);

    let code = wait_for_callback(listener, &state)?;
    let form = format!(
        "client_id={}&grant_type=authorization_code&code={}&redirect_uri={}&code_verifier={}",
        url_encode(client_id),
        url_encode(&code),
        url_encode(&redirect_uri),
        url_encode(&verifier),
    );

    let resp = post_token_form(&form)?;
    let refresh_token = resp
        .refresh_token
        .ok_or_else(|| "Spotify did not return a refresh_token".to_string())?;

    println!("Spotify account linked successfully!\n");
    Ok(TokenStore {
        client_id: client_id.to_string(),
        access_token: resp.access_token,
        refresh_token,
        expires_at: now_secs() + resp.expires_in,
    })
}

/// Refreshes the access token using the stored refresh token.
pub fn refresh_tokens(tokens: &mut TokenStore) -> Result<(), String> {
    let form = format!(
        "client_id={}&grant_type=refresh_token&refresh_token={}",
        url_encode(&tokens.client_id),
        url_encode(&tokens.refresh_token),
    );
    let resp = post_token_form(&form)?;
    tokens.access_token = resp.access_token;
    if let Some(rt) = resp.refresh_token {
        if !rt.is_empty() {
            tokens.refresh_token = rt;
        }
    }
    tokens.expires_at = now_secs() + resp.expires_in;
    Ok(())
}

fn post_token_form(form_body: &str) -> Result<TokenResponse, String> {
    let mut child = Command::new("curl")
        .args([
            "-sS",
            "--connect-timeout",
            "10",
            "--max-time",
            "20",
            "-X",
            "POST",
            "-H",
            "Content-Type: application/x-www-form-urlencoded",
            "--data-binary",
            "@-",
            "-w",
            "\n%{http_code}",
            SPOTIFY_TOKEN_URL,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to run curl: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(form_body.as_bytes())
            .map_err(|e| format!("write curl stdin: {e}"))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("wait curl: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("curl token request failed: {}", err.trim()));
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let (body, code_str) = text
        .rsplit_once('\n')
        .ok_or_else(|| "unexpected curl output".to_string())?;
    let status: u16 = code_str.trim().parse().unwrap_or(0);
    if status != 200 {
        return Err(format!("Spotify token HTTP {status}: {}", body.trim()));
    }
    serde_json::from_str(body).map_err(|e| format!("parse token JSON: {e}"))
}

fn wait_for_callback(listener: TcpListener, expected_state: &str) -> Result<String, String> {
    for stream in listener.incoming() {
        let mut stream = stream.map_err(|e| format!("accept callback: {e}"))?;
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).unwrap_or(0);
        let req = String::from_utf8_lossy(&buf[..n]);
        let first_line = req.lines().next().unwrap_or("");
        let path = first_line.split_whitespace().nth(1).unwrap_or("");

        if !path.starts_with("/callback") {
            let _ = write_http(&mut stream, 404, "Not found");
            continue;
        }

        let query = path.split_once('?').map_or("", |(_, q)| q);
        let mut code = None;
        let mut state = None;
        let mut error = None;
        for pair in query.split('&') {
            let Some((k, v)) = pair.split_once('=') else { continue };
            match k {
                "code" => code = Some(url_decode(v)),
                "state" => state = Some(url_decode(v)),
                "error" => error = Some(url_decode(v)),
                _ => {}
            }
        }

        if let Some(err) = error {
            let _ = write_http(
                &mut stream,
                400,
                &format!("<h1>Spotify Login Cancelled</h1><p>Error: {err}</p>"),
            );
            return Err(format!("Spotify authorization error: {err}"));
        }

        if state.as_deref() != Some(expected_state) {
            let _ = write_http(&mut stream, 400, "<h1>State mismatch</h1><p>Please retry login.</p>");
            return Err("OAuth state mismatch".to_string());
        }

        if let Some(c) = code {
            let _ = write_http(
                &mut stream,
                200,
                "<h1>Spotify Linked to Z-ROX!</h1><p>You can close this tab and jump into GTA VI.</p>",
            );
            return Ok(c);
        }

        let _ = write_http(&mut stream, 400, "<h1>Missing authorization code</h1>");
    }
    Err("callback listener closed".to_string())
}

fn write_http(stream: &mut impl Write, status: u16, body: &str) -> std::io::Result<()> {
    let reason = if status == 200 { "OK" } else { "Bad Request" };
    let html = format!(
        "<!doctype html><html><body style='font-family:sans-serif;background:#121212;color:#eee;padding:2rem'>{body}</body></html>"
    );
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
        html.len()
    );
    stream.write_all(resp.as_bytes())?;
    stream.flush()
}

fn open_browser(url: &str) {
    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("cmd")
            .args(["/C", "start", "", url])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
}

pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_generates_valid_s256() {
        let (v, c, s) = generate_pkce().unwrap();
        assert!(v.len() >= 43);
        assert!(!c.is_empty());
        assert!(!s.is_empty());
        let expected = URL_SAFE_NO_PAD.encode(Sha256::digest(v.as_bytes()));
        assert_eq!(c, expected);
    }

    #[test]
    fn url_encode_decode_roundtrip() {
        let raw = "http://127.0.0.1:8888/callback?a=1&b=hello world";
        let enc = url_encode(raw);
        assert!(!enc.contains(' '));
        assert_eq!(url_decode(&enc), raw);
    }
}
