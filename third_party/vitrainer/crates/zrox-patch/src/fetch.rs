//! Downloads, through the `curl` that ships with Windows 10 and later (and with macOS and most
//! Linux systems), over https or plain http. Nothing downloaded is trusted for how it arrived:
//! signed documents are checked against the release keys and files against the SHA-256 the signed
//! document gives, so the transport only has to deliver bytes. https (what Z-ROX's own addresses
//! use) adds privacy and makes withholding new documents harder; the documents' expiry covers that
//! on plain http.

use std::path::Path;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::signed::sha256_hex;

/// Abandons a group of downloads: [`Abort::abort`] kills every `curl` of the group still running
/// (its download then fails at once) and makes new ones fail without starting.
#[derive(Default)]
pub struct Abort {
    aborted: AtomicBool,
    running: Mutex<Vec<Arc<Mutex<Child>>>>,
}

impl Abort {
    pub fn abort(&self) {
        self.aborted.store(true, Ordering::SeqCst);
        let running = std::mem::take(&mut *self.running.lock().unwrap_or_else(|e| e.into_inner()));
        for c in running {
            let _ = c.lock().unwrap_or_else(|e| e.into_inner()).kill();
        }
    }

    pub fn is_aborted(&self) -> bool {
        self.aborted.load(Ordering::SeqCst)
    }

    fn register(&self, child: &Arc<Mutex<Child>>) {
        self.running.lock().unwrap_or_else(|e| e.into_inner()).push(child.clone());
        // Aborted while it was starting: `abort` may have missed it.
        if self.is_aborted() {
            let _ = child.lock().unwrap_or_else(|e| e.into_inner()).kill();
        }
    }
}

/// What a download error says when it was abandoned through an [`Abort`].
const ABANDONED: &str = "abandoned: too slow";

/// Downloads `url` (http or https) into memory, refusing more than `max` bytes. The limit holds
/// while the data arrives (a server that never stops sending can't fill memory or disk), and a
/// transfer that stalls (under 1 KiB/s for 30 s) is abandoned.
pub fn get(url: &str, max: u64) -> Result<Vec<u8>, String> {
    curl_to_memory(url, &[], max, None)
}

/// [`get`] for a small file that must arrive within `limit` (no retries), and that `abort` can
/// abandon sooner.
pub fn get_within(url: &str, max: u64, limit: Duration, abort: &Abort) -> Result<Vec<u8>, String> {
    let secs = seconds(limit);
    curl_to_memory(url, &["--connect-timeout", &secs, "--max-time", &secs, "--retry", "0"], max, Some(abort))
}

/// `d` as curl takes a time: seconds, with a decimal part.
fn seconds(d: Duration) -> String {
    format!("{:.1}", d.as_secs_f64().max(0.1))
}

/// Downloads a signed document at `url` and its `.sig` file next to it.
pub fn get_signed(url: &str, max_doc: u64, max_sig: u64) -> Result<(Vec<u8>, Vec<u8>), String> {
    let doc = get(url, max_doc)?;
    let sig = get(&format!("{url}.sig"), max_sig)?;
    Ok((doc, sig))
}

/// Runs curl for `url`. Options in `extra` come after the defaults, so they override them (curl takes
/// the last of a repeated option).
fn curl_to_memory(url: &str, extra: &[&str], max: u64, abort: Option<&Abort>) -> Result<Vec<u8>, String> {
    use std::io::Read;
    use std::process::Stdio;
    if !is_web_url(url) {
        return Err(format!("{url}: only http and https URLs are fetched"));
    }
    if abort.is_some_and(Abort::is_aborted) {
        return Err(format!("{url}: {ABANDONED}"));
    }
    let mut cmd = Command::new(curl());
    cmd.args(["--fail", "--silent", "--show-error", "--location", "--max-redirs", "5"])
        .args(["--proto", "=http,https", "--proto-redir", "=http,https", "--tlsv1.2"]);
    // Windows Schannel fails with CRYPT_E_NO_REVOCATION_CHECK (0x80092012) when an ISP/firewall/AV
    // blocks OCSP/CRL checks; best-effort still verifies the full cert chain & hostname.
    #[cfg(windows)]
    cmd.arg("--ssl-revoke-best-effort");
    let mut child = cmd
        .args(["--connect-timeout", "15", "--max-time", "900", "--retry", "2"])
        .args(["--speed-limit", "1024", "--speed-time", "30"])
        .args(["--max-filesize", &max.to_string()])
        .args(extra)
        .arg("--")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .no_window()
        .spawn()
        .map_err(|e| format!("cannot run curl ({e}); it comes with Windows 10 and later"))?;
    let (Some(mut stdout), stderr) = (child.stdout.take(), child.stderr.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("curl: no output pipe".into());
    };
    let child = Arc::new(Mutex::new(child));
    if let Some(a) = abort {
        a.register(&child);
    }
    let lock = || child.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::new();
    let read = (&mut stdout).take(max + 1).read_to_end(&mut out);
    if out.len() as u64 > max {
        let _ = lock().kill();
        let _ = lock().wait();
        return Err(format!("{url}: larger than {max} bytes; refusing it"));
    }
    drop(stdout);
    let mut err = String::new();
    if let Some(mut e) = stderr {
        let _ = e.read_to_string(&mut err);
    }
    let status = lock().wait().map_err(|e| format!("curl: {e}"))?;
    if abort.is_some_and(Abort::is_aborted) && !status.success() {
        return Err(format!("{url}: {ABANDONED}"));
    }
    read.map_err(|e| format!("download of {url} failed: {e}"))?;
    if !status.success() {
        if err.contains("returned error: 404") {
            return Err(format!("{url}: {NOT_FOUND}"));
        }
        return Err(format!("download of {url} failed: {}", err.trim()));
    }
    Ok(out)
}

/// What a download error says when the server answered 404: the file isn't published.
const NOT_FOUND: &str = "not published (404)";

/// Whether `err`, from [`get`], means the server answered 404 (reachable, but no such file).
pub fn is_not_found(err: &str) -> bool {
    err.ends_with(NOT_FOUND)
}

/// Whether `url` is an http or https URL.
pub fn is_web_url(url: &str) -> bool {
    let u = url.to_ascii_lowercase();
    u.starts_with("https://") || u.starts_with("http://")
}

/// Downloads a file that must be exactly `size` bytes with SHA-256 `sha256`.
pub fn get_checked(url: &str, size: u64, sha256: &str) -> Result<Vec<u8>, String> {
    let data = get(url, size)?;
    if data.len() as u64 != size || !sha256_hex(&data).eq_ignore_ascii_case(sha256) {
        return Err(format!(
            "{url}: the download is not the file that was signed (size or SHA-256 differs)"
        ));
    }
    Ok(data)
}

fn curl() -> std::ffi::OsString {
    // Windows' own copy, so a curl.exe dropped into the game folder is never the one that runs.
    if cfg!(windows) {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let p = Path::new(&root).join("System32").join("curl.exe");
            if p.exists() {
                return p.into_os_string();
            }
        }
    }
    "curl".into()
}

/// Takes `member` out of the zip `archive` (already checked), which must be exactly `size` bytes
/// with SHA-256 `sha256`. Reads at most `size + 1` bytes of it, so a zip bomb can't fill memory.
pub fn zip_member(archive: &[u8], member: &str, size: u64, sha256: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(archive)).map_err(|e| format!("the release zip: {e}"))?;
    let mut f = z.by_name(member).map_err(|e| format!("the release zip has no {member}: {e}"))?;
    let mut out = Vec::with_capacity(size.min(64 << 20) as usize);
    (&mut f)
        .take(size + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("the release zip's {member}: {e}"))?;
    if out.len() as u64 != size || !sha256_hex(&out).eq_ignore_ascii_case(sha256) {
        return Err(format!(
            "{member} in the release zip is not the file that was signed (size or SHA-256 differs)"
        ));
    }
    Ok(out)
}

/// Writes `data` to `path` through a temporary file beside it, so a failure never leaves half a
/// file. Creates the parent folder.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".download");
    let tmp = std::path::PathBuf::from(tmp);
    std::fs::write(&tmp, data).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot replace {}: {e}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip_of(name: &str, data: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        w.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(data).unwrap();
        w.finish().unwrap().into_inner()
    }

    #[test]
    #[ignore = "needs the network"]
    fn a_missing_file_is_not_found() {
        let e = get(
            "https://example.invalid",
            1 << 20,
        )
        .unwrap_err();
        assert!(is_not_found(&e), "{e}");
        assert!(!is_not_found("download of x failed: Could not resolve host"));
    }

    /// A server that accepts connections and never answers.
    fn silent_server() -> (std::net::TcpListener, String) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/update-v1.toml", l.local_addr().unwrap());
        (l, url)
    }

    #[test]
    fn a_silent_server_is_given_up_on() {
        let (_l, url) = silent_server();
        let t = std::time::Instant::now();
        let e = get_within(&url, 1024, Duration::from_millis(500), &Abort::default()).unwrap_err();
        assert!(t.elapsed() < Duration::from_secs(3), "{e} after {:?}", t.elapsed());
    }

    #[test]
    fn abort_kills_running_downloads() {
        let (_l, url) = silent_server();
        let abort = Abort::default();
        let t = std::time::Instant::now();
        std::thread::scope(|s| {
            let jobs: Vec<_> = (0..3).map(|_| s.spawn(|| get_within(&url, 1024, Duration::from_secs(60), &abort))).collect();
            std::thread::sleep(Duration::from_millis(300));
            abort.abort();
            for j in jobs {
                let e = j.join().unwrap().unwrap_err();
                assert!(e.ends_with(ABANDONED), "{e}");
            }
        });
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        assert!(get_within(&url, 1024, Duration::from_secs(60), &abort).unwrap_err().ends_with(ABANDONED), "none start after");
    }

    #[test]
    fn members_come_out_checked() {
        let z = zip_of("zrox.exe", b"program bytes");
        let sha = sha256_hex(b"program bytes");
        assert_eq!(zip_member(&z, "zrox.exe", 13, &sha).unwrap(), b"program bytes");
        assert!(zip_member(&z, "zrox.exe", 13, &sha256_hex(b"other")).is_err(), "wrong hash");
        assert!(zip_member(&z, "zrox.exe", 5, &sha).is_err(), "bigger than signed");
        assert!(zip_member(&z, "other.exe", 13, &sha).is_err(), "missing");
        assert!(zip_member(b"not a zip", "zrox.exe", 13, &sha).is_err());
    }
}

/// Starts a console program without a console window: Z-ROX is a windowed program, and each `curl`
/// would otherwise flash one up on the player's screen.
trait NoWindow {
    fn no_window(&mut self) -> &mut Self;
}

impl NoWindow for Command {
    #[cfg(windows)]
    fn no_window(&mut self) -> &mut Self {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        self.creation_flags(CREATE_NO_WINDOW)
    }
    #[cfg(not(windows))]
    fn no_window(&mut self) -> &mut Self {
        self
    }
}
