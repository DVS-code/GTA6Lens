//! Signed updates of Z-ROX itself, including the updater.
//!
//! Every release publishes `update-v1.toml` (the files of the release, each with its download URL,
//! size and SHA-256) and `update-v1.toml.sig` (its Ed25519 signature; see [`crate::signed`] for
//! what the documents defend against). Before the game starts, [`check_and_apply`]:
//!
//! 1. takes the update lock (`.zrox-update.lock`), so two copies never update at once, and
//!    finishes an update that was interrupted (see 6);
//! 2. downloads the manifest and checks its signature against the keys built into this program,
//!    its kind, format and expiry, and stops unless its version is newer than the running one;
//! 3. downloads every file that differs from what is installed, holding each to the manifest's
//!    size while it arrives and to its SHA-256 after: nothing goes further unless **all** are good;
//! 4. stages them next to where they go (`<file>.download`), so a full disk or a locked folder
//!    fails here, before anything installed has changed;
//! 5. **tests the new updater**: a new `zrox.exe` (or a new copy of the running program) must run
//!    `--self-test` and report exactly the manifest's version, or nothing is installed. An update
//!    can therefore never install a program that can't start and update itself again;
//! 6. writes a journal of the swaps, then swaps every staged file into place (renames, retried
//!    while a virus scanner holds a fresh file). The running program is renamed aside to
//!    `<name>.previous.exe` and kept: if a new version misbehaves, run that one (it doesn't update
//!    itself) until a fixed release is out. If the process dies between swaps, the next start
//!    finds the journal and completes them, since every staged file was already verified.
//!
//! A bad release is fixed by publishing a newer one; nothing is ever downgraded. The user's own
//! files (`zrox.toml`) are never replaced, and a bundled mod they deleted is not brought back.
//! Then mods installed from the [store](crate::store) are updated the same way.
//! `[zrox] update = false` in `zrox.toml` turns all of it off, as does the environment variable
//! `ZROX_NO_UPDATE`.
//!
//! A manifest may also carry test releases for some A/B test groups; each copy takes the newest
//! release its own group may have (see [`crate::ab`]).
//!
//! The manifest's file name carries its format (`-v1`). Should the format ever change, releases
//! keep publishing a `-v1` manifest describing a release whose updater reads the new format, so
//! every installed copy can still get there.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use zrox_layout::ABI_VERSION;
use zrox_rt::config::{Config, Settings};

use crate::fetch;
use crate::signed::{self, sha256_hex, FileEntry, MAX_DOC, PLATFORM};
use crate::store;

/// Where the newest release's files are published (GitHub).
pub const RELEASES_URL: &str = "https://example.invalid";
/// Redundant mirror for signed update manifests & beta binaries (Cloudflare).
pub const CLOUDFLARE_RELEASES_URL: &str = "https://example.invalid";
/// The newest release's manifest.
pub const MANIFEST_FILE: &str = "update-v1.toml";
/// Points the updater and the store at another http(s) folder holding `update-v1.toml`,
/// `store-v1.toml` and their signatures (a mirror, or a test server). They must still be signed
/// with a release key, so this can't make the updater install anything else.
pub const SOURCE_ENV: &str = "ZROX_UPDATE_SOURCE";

/// The folder the signed documents come from: [`SOURCE_ENV`] if set to an http(s) URL, else
/// [`RELEASES_URL`].
pub fn source() -> String {
    match std::env::var(SOURCE_ENV) {
        Ok(u) if crate::fetch::is_web_url(&u) => u.trim_end_matches('/').to_string(),
        _ => RELEASES_URL.into(),
    }
}
/// Set in the environment to skip updates (the updater sets it for the programs it starts, so a
/// restart never checks twice).
pub const NO_UPDATE_ENV: &str = "ZROX_NO_UPDATE";
/// The argument every Z-ROX program answers with [`self_test_line`].
pub const SELF_TEST_ARG: &str = "--self-test";
/// Programs of a release that must pass the self-test before they are installed (besides the
/// running one).
const SELF_TESTED: &[&str] = &["zrox.exe"];
/// Largest single file of a release.
const MAX_FILE: u64 = 512 << 20;
const LOCK_FILE: &str = ".zrox-update.lock";
const JOURNAL_FILE: &str = ".zrox-update.journal";
/// A lock older than this was left by a process that died.
const STALE_LOCK: Duration = Duration::from_secs(30 * 60);
const SELF_TEST_TIMEOUT: Duration = Duration::from_secs(60);

/// What [`check_and_apply`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Turned off (`[zrox] update = false`, `ZROX_NO_UPDATE`, or running `*.previous.exe`).
    Disabled,
    UpToDate,
    /// A newer release was not installed: the player chose to skip it, now or for a while.
    Skipped,
    /// Updated to `version`. With `restart`, the running program was replaced: start it again.
    Updated {
        version: String,
        restart: bool,
    },
}

pub struct Options {
    pub manifest_url: String,
    /// The version installed now.
    pub current_version: String,
    /// The running program, which is replaced by moving it aside.
    pub current_exe: Option<PathBuf>,
    /// Progress and warnings, one line each.
    pub log: fn(&str),
    /// Also update mods installed from the store.
    pub store: bool,
    /// Asked before a newer release is installed (not for an explicit `update` command).
    pub ask: fn(&Offer) -> Decision,
}

/// A newer release, as offered to the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub current: String,
    pub version: String,
    pub notes: String,
}

/// The player's answer to an [`Offer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Update,
    /// Not now; ask again next time.
    Skip,
    /// Not now, and don't ask (or check) again for this many days.
    SkipForDays(u32),
}

/// The days of "Don't ask me again" in the update prompt.
pub const SNOOZE_DAYS: u32 = 7;
const STATE_FILE: &str = ".zrox-update-state.toml";

/// How a user-added runtime launches the game.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RuntimeKind {
    /// An external VIctory executable, invoked as `<path> run <exe> --execute`.
    Victory { path: String },
    /// A custom command (`{exe}` is replaced with the game path, or appended if absent).
    Custom { command: String },
}

/// A user-added runtime saved in `.zrox-update-state.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeEntry {
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub kind: RuntimeKind,
}

/// What the updater remembers between runs (`.zrox-update-state.toml`).
#[derive(Debug, Default, Serialize, Deserialize)]
struct UpdateState {
    /// Unix seconds before which the player asked not to be asked.
    #[serde(default)]
    snooze_until: u64,
    /// Stored `ab_group` (four hex digits, `0000` to `ffff`) when no local seed is available.
    #[serde(default, alias = "ab_id", skip_serializing_if = "String::is_empty")]
    ab_group: String,
    /// Opted into `ab_group`-exclusive beta/test releases via the launcher's "Become Beta Tester"
    /// toggle. When `false`, the copy's `ab_group` is still defined but not used for update checks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    beta: bool,
    /// Selected runtime id (empty = built-in VIctory).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    selected_runtime: String,
    /// Previously added VIctory / custom runtimes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    runtimes: Vec<RuntimeEntry>,
    /// The version the player went back from ([`roll_back`]): not offered again (a newer one is).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    went_back_from: String,
    /// Last user-selected game `.exe` path, remembered across launches.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    game_exe: String,
}

/// The last user-selected game `.exe` path remembered in `dir`, if any.
pub fn saved_game_exe(dir: &Path) -> Option<PathBuf> {
    let p = UpdateState::load(dir).game_exe;
    if p.is_empty() { None } else { Some(PathBuf::from(p)) }
}

/// Remembers the user-selected game `.exe` path in `dir` so future launches don't ask again.
pub fn set_saved_game_exe(dir: &Path, exe: &Path) -> Result<(), String> {
    let mut state = UpdateState::load(dir);
    state.game_exe = exe.to_string_lossy().into_owned();
    state.save(dir)
}

/// Whether the "Become Beta Tester" toggle is enabled in `dir`.
pub fn is_beta_tester(dir: &Path) -> bool {
    UpdateState::load(dir).beta
}

/// Enables or disables the "Become Beta Tester" toggle in `dir`.
/// Enabling clears any update snooze so beta releases are checked right away.
pub fn set_beta_tester(dir: &Path, enabled: bool) -> Result<(), String> {
    let mut state = UpdateState::load(dir);
    state.beta = enabled;
    if enabled {
        state.snooze_until = 0;
    }
    state.save(dir)
}

/// Previously added runtimes in `dir`.
pub fn saved_runtimes(dir: &Path) -> Vec<RuntimeEntry> {
    UpdateState::load(dir).runtimes
}

/// The currently selected external/custom runtime (`None` means built-in VIctory).
pub fn selected_runtime(dir: &Path) -> Option<RuntimeEntry> {
    let state = UpdateState::load(dir);
    if state.selected_runtime.is_empty() {
        return None;
    }
    state.runtimes.into_iter().find(|r| r.id == state.selected_runtime)
}

/// Selects a runtime by `id` (`None` = built-in VIctory).
pub fn select_runtime(dir: &Path, id: Option<&str>) -> Result<(), String> {
    let mut state = UpdateState::load(dir);
    match id {
        None | Some("") => state.selected_runtime.clear(),
        Some(id) => {
            if !state.runtimes.iter().any(|r| r.id == id) {
                return Err(format!("unknown runtime `{id}`"));
            }
            state.selected_runtime = id.to_string();
        }
    }
    state.save(dir)
}

/// Adds a new VIctory or custom runtime with a user-chosen `name`, selects it, and returns it.
pub fn add_runtime(dir: &Path, name: &str, kind: RuntimeKind) -> Result<RuntimeEntry, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("runtime name cannot be empty".into());
    }
    let mut state = UpdateState::load(dir);
    let base: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .to_string();
    let base = if base.is_empty() { "runtime".to_string() } else { base };
    let mut id = base.clone();
    let mut n = 2u32;
    while state.runtimes.iter().any(|r| r.id == id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    let entry = RuntimeEntry {
        id: id.clone(),
        name: name.to_string(),
        kind,
    };
    state.runtimes.push(entry.clone());
    state.selected_runtime = id;
    state.save(dir)?;
    Ok(entry)
}

/// This copy's `ab_group` (see [`crate::ab`]): [`crate::ab::GROUP_ENV`] if set, else from the
/// local `ab_group` seed, else a random group kept in the Z-ROX folder.
///
/// Always defined even when "Become Beta Tester" is off; whether it is used for `[[test]]` update
/// checks is decided by [`active_ab_group`].
pub fn ab_group(dir: &Path) -> u16 {
    if let Some(g) = std::env::var(crate::ab::GROUP_ENV)
        .ok()
        .and_then(|g| crate::ab::parse_group(&g).ok())
    {
        return g;
    }
    if let Some(g) = crate::ab::system_ab_group() {
        return g;
    }
    let mut state = UpdateState::load(dir);
    if !state.ab_group.is_empty() {
        if let Ok(g) = crate::ab::parse_group(&state.ab_group) {
            return g;
        }
        return crate::ab::group_of(&state.ab_group);
    }
    let g = crate::ab::random_ab_group();
    state.ab_group = format!("{g:04x}");
    // Unsaved, the group may change next time; that is all.
    let _ = state.save(dir);
    g
}

/// The `ab_group` to use when checking `[[test]]` releases: `Some(group)` if [`crate::ab::GROUP_ENV`]
/// is set or "Become Beta Tester" is enabled, otherwise `None` (the copy's `ab_group` is still
/// defined and persisted by calling [`ab_group`], just not used).
pub fn active_ab_group(dir: &Path) -> Option<u16> {
    let env_override = std::env::var(crate::ab::GROUP_ENV)
        .ok()
        .and_then(|g| crate::ab::parse_group(&g).ok());
    let group = ab_group(dir);
    if env_override.is_some() || UpdateState::load(dir).beta {
        Some(group)
    } else {
        None
    }
}

impl UpdateState {
    fn load(dir: &Path) -> Self {
        std::fs::read_to_string(dir.join(STATE_FILE))
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default()
    }
    fn save(&self, dir: &Path) -> Result<(), String> {
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        fetch::write_atomic(&dir.join(STATE_FILE), text.as_bytes())
    }
}

impl Default for Options {
    fn default() -> Self {
        Self {
            manifest_url: format!("{}/{MANIFEST_FILE}", source()),
            current_version: env!("CARGO_PKG_VERSION").into(),
            current_exe: std::env::current_exe().ok(),
            log: |l| eprintln!("{l}"),
            store: true,
            ask: |_| Decision::Update,
        }
    }
}

/// What a program prints for `--self-test` when it can run and update itself.
pub fn self_test_line(version: &str) -> String {
    format!("zrox self-test ok {version}")
}

/// The `--self-test` check: everything the updater needs at start works. Returns the line to print.
pub fn self_test(version: &str) -> Result<String, String> {
    signed::parse_keys(signed::PUBLIC_KEYS_TEXT)?;
    semver::Version::parse(version).map_err(|e| format!("version {version}: {e}"))?;
    Ok(self_test_line(version))
}

/// Whether `[zrox] update` in `<dir>/zrox.toml` allows updates (it does when the file or the
/// setting is missing).
pub fn enabled_in(dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(dir.join("zrox.toml")) else {
        return true;
    };
    let (cfg, _) = Config::parse(&text);
    Settings::from_config(&cfg).0.update
}

/// `<dir>/<stem>.previous.exe` for `<dir>/<stem>.exe`.
pub fn previous_path(exe: &Path) -> PathBuf {
    let stem = exe.file_stem().unwrap_or_default().to_string_lossy();
    exe.with_file_name(format!("{stem}.previous.exe"))
}

fn is_previous(exe: &Path) -> bool {
    exe.file_stem()
        .is_some_and(|s| s.to_string_lossy().to_ascii_lowercase().ends_with(".previous"))
}

/// Checks for a newer signed release and installs it into `dir` (the Z-ROX folder, which is the
/// game folder). Errors leave the installed files as they were; the caller should report them and
/// carry on with what is installed.
pub fn check_and_apply(dir: &Path, opts: &Options) -> Result<Outcome, String> {
    if opts.current_exe.as_deref().is_some_and(is_previous) {
        (opts.log)("Z-ROX: this is the previous version, kept after an update; it doesn't update itself");
        return Ok(Outcome::Disabled);
    }
    if std::env::var_os(NO_UPDATE_ENV).is_some() || !enabled_in(dir) {
        // Still finish an interrupted update: half-swapped files are worse than either version.
        let _lock = Lock::take(dir)?;
        return Ok(match resume(dir, opts)? {
            Some(restart) => Outcome::Updated {
                version: "(interrupted update)".into(),
                restart,
            },
            None => Outcome::Disabled,
        });
    }
    run(dir, opts, true)
}

/// Checks whether a newer signed release is available in `opts.manifest_url` without installing it.
/// Returns `Ok(Some(Offer))` when an update is available (respecting `active_ab_group` and
/// `went_back_from`), or `Ok(None)` when up to date, disabled, snoozed, or no manifest exists.
pub fn check_offer(dir: &Path, opts: &Options) -> Result<Option<Offer>, String> {
    if opts.current_exe.as_deref().is_some_and(is_previous)
        || std::env::var_os(NO_UPDATE_ENV).is_some()
        || !enabled_in(dir)
    {
        return Ok(None);
    }
    if !cfg!(windows) && !cfg!(test) {
        return Ok(None);
    }
    let state = UpdateState::load(dir);
    let now = signed::now();
    if state.snooze_until > now {
        return Ok(None);
    }
    check_offer_inner(dir, opts, &state, now)
}

/// Immediately checks for an available update (ignoring `ZROX_NO_UPDATE` and snooze), used when
/// the user explicitly toggles "Become Beta Tester" or requests an update check.
pub fn check_offer_now(dir: &Path, opts: &Options) -> Result<Option<Offer>, String> {
    if opts.current_exe.as_deref().is_some_and(is_previous) {
        return Ok(None);
    }
    if !cfg!(windows) && !cfg!(test) {
        return Ok(None);
    }
    let state = UpdateState::load(dir);
    let now = signed::now();
    check_offer_inner(dir, opts, &state, now)
}

/// Fetches and verifies the signed update manifest from `manifest_url` — and, when using the
/// default GitHub URL, also checks [`CLOUDFLARE_RELEASES_URL`] in parallel for redundancy —
/// returning the newest validly signed manifest for `active_group`.
fn fetch_best_manifest(
    manifest_url: &str,
    active_group: Option<u16>,
    keys: &[ed25519_dalek::VerifyingKey],
    now: u64,
) -> Result<Option<signed::UpdateManifest>, String> {
    let default_url = format!("{RELEASES_URL}/{MANIFEST_FILE}");
    let mut urls = vec![manifest_url.to_string()];
    if manifest_url == default_url {
        urls.push(format!("{CLOUDFLARE_RELEASES_URL}/{MANIFEST_FILE}"));
    }

    let results: Vec<Result<Option<signed::UpdateManifest>, String>> = std::thread::scope(|s| {
        let handles: Vec<_> = urls
            .iter()
            .map(|url| {
                s.spawn(move || {
                    let sig_url = format!("{url}.sig");
                    let (doc, sig) = match (fetch::get(url, MAX_DOC), fetch::get(&sig_url, 4096)) {
                        (Ok(d), Ok(s)) => (d, s),
                        (Err(e), _) | (_, Err(e)) if fetch::is_not_found(&e) => return Ok(None),
                        (Err(e), _) | (_, Err(e)) => return Err(e),
                    };
                    let m = signed::parse_update(&doc, &sig, keys, now)?;
                    if m.platform != PLATFORM {
                        return Err(format!("the update is for {}, not {PLATFORM}", m.platform));
                    }
                    Ok(Some(m))
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|_| Err("manifest fetch thread panicked".into())))
            .collect()
    });

    let mut best: Option<signed::UpdateManifest> = None;
    let mut any_ok = false;
    let mut first_err: Option<String> = None;
    for res in results {
        match res {
            Ok(Some(m)) => {
                any_ok = true;
                if best
                    .as_ref()
                    .is_none_or(|cur| signed::newer_manifest(&m, cur, active_group))
                {
                    best = Some(m);
                }
            }
            Ok(None) => {
                any_ok = true;
            }
            Err(e) => {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }
    }
    if best.is_some() || any_ok {
        Ok(best)
    } else {
        Err(first_err.unwrap_or_else(|| "could not fetch update manifest".into()))
    }
}

fn check_offer_inner(dir: &Path, opts: &Options, state: &UpdateState, now: u64) -> Result<Option<Offer>, String> {
    let active_group = active_ab_group(dir);
    let keys = signed::release_keys();
    let Some(m) = fetch_best_manifest(&opts.manifest_url, active_group, &keys, now)? else {
        return Ok(None);
    };
    let r = m.release_for(active_group);
    if !signed::is_newer(r.version, &opts.current_version) || r.version == state.went_back_from {
        return Ok(None);
    }
    Ok(Some(Offer {
        current: opts.current_version.clone(),
        version: r.version.into(),
        notes: r.notes.into(),
    }))
}

/// [`check_and_apply`], even when updates are turned off or snoozed, and without asking (for an
/// explicit `update` command).
pub fn check_and_apply_forced(dir: &Path, opts: &Options) -> Result<Outcome, String> {
    run(dir, opts, false)
}

fn run(dir: &Path, opts: &Options, ask: bool) -> Result<Outcome, String> {
    // Whatever happens, programs started from here on don't check again.
    std::env::set_var(NO_UPDATE_ENV, "1");
    let log = opts.log;
    let _lock = Lock::take(dir)?;
    if let Some(restart) = resume(dir, opts)? {
        return Ok(Outcome::Updated {
            version: "(interrupted update)".into(),
            restart,
        });
    }
    if !cfg!(windows) && !cfg!(test) {
        return Err(format!("releases are published for {PLATFORM} only"));
    }
    // Always ensure `ab_group` is defined; only use it for `[[test]]` releases if beta is enabled
    // (or `ZROX_AB_TEST_GROUP` is explicitly set).
    let active_group = active_ab_group(dir);
    let mut state = UpdateState::load(dir);
    let now = signed::now();
    if ask && state.snooze_until > now {
        // Asked not to be asked: no check either. Store mods are still checked (revocations).
        if opts.store {
            if let Err(e) = store::upgrade_all(dir, log) {
                log(&format!("Z-ROX: mod updates skipped: {e}"));
            }
        }
        return Ok(Outcome::Skipped);
    }
    log("Z-ROX: checking for updates");
    let keys = signed::release_keys();
    let Some(m) = fetch_best_manifest(&opts.manifest_url, active_group, &keys, now)? else {
        // Neither source has a manifest yet: nothing to update to, which is not an error.
        if opts.store {
            if let Err(e) = store::upgrade_all(dir, log) {
                log(&format!("Z-ROX: mod updates skipped: {e}"));
            }
        }
        return Ok(Outcome::UpToDate);
    };
    let r = m.release_for(active_group);
    let mut newer = signed::is_newer(r.version, &opts.current_version);
    if newer && ask && r.version == state.went_back_from {
        log(&format!("Z-ROX: {} is available; not offered, since you went back from it", r.version));
        newer = false;
    }
    let decision = if newer && ask {
        (opts.ask)(&Offer {
            current: opts.current_version.clone(),
            version: r.version.into(),
            notes: r.notes.into(),
        })
    } else {
        Decision::Update
    };
    if let Decision::SkipForDays(days) = decision {
        state.snooze_until = now + u64::from(days) * 86_400;
        if let Err(e) = state.save(dir) {
            log(&format!("Z-ROX: can't remember to wait {days} days: {e}"));
        }
    }
    let outcome = if newer && decision != Decision::Update {
        log(&format!("Z-ROX: {} is available; skipped", r.version));
        Outcome::Skipped
    } else if newer {
        let test = r.groups.map_or(String::new(), |g| {
            format!(" (a test release, for A/B test groups {})", g.join(", "))
        });
        log(&format!("Z-ROX: updating {} -> {}{test}", opts.current_version, r.version));
        if !r.notes.is_empty() {
            log(&format!("  {}", r.notes));
        }
        let restart = install(dir, r.files, r.version, opts)?;
        if r.abi != ABI_VERSION {
            log(&format!(
                "Z-ROX: this release links mods built for Z-ROX ABI {}; mods built for ABI {ABI_VERSION} need updating",
                r.abi
            ));
        }
        Outcome::Updated {
            version: r.version.into(),
            restart,
        }
    } else {
        Outcome::UpToDate
    };
    // A program about to be replaced doesn't update mods: the new one will, with its own rules.
    if opts.store && !matches!(outcome, Outcome::Updated { restart: true, .. }) {
        if let Err(e) = store::upgrade_all(dir, log) {
            log(&format!("Z-ROX: mod updates skipped: {e}"));
        }
    }
    Ok(outcome)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Which files of a release need writing.
pub fn plan<'a>(dir: &Path, files: &'a [FileEntry]) -> Vec<&'a FileEntry> {
    files
        .iter()
        .filter(|f| {
            let dest = dir.join(&f.path);
            match std::fs::read(&dest) {
                Ok(have) => !f.keep && !sha256_hex(&have).eq_ignore_ascii_case(&f.sha256),
                Err(_) => !f.optional,
            }
        })
        .collect()
}

/// Where a file is staged: next to its destination (same volume, so the swap is a rename). A
/// program keeps its `.exe` ending so it can be run for the self-test.
fn staged_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(".download");
    if dest.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
        s.push(".exe");
    }
    PathBuf::from(s)
}

/// One planned swap, as kept in the journal (paths relative to the Z-ROX folder).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Swap {
    dest: String,
    staged: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Journal {
    #[serde(default)]
    swap: Vec<Swap>,
}

fn rel(dir: &Path, p: &Path) -> String {
    p.strip_prefix(dir).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

/// Downloads, checks, stages, tests and swaps in every file that needs writing. Returns whether the
/// running program was replaced.
fn install(dir: &Path, files: &[FileEntry], version: &str, opts: &Options) -> Result<bool, String> {
    let log = opts.log;
    let todo = plan(dir, files);
    // 3. Download everything first.
    let mut got = Vec::with_capacity(todo.len());
    // Release zips, downloaded once however many files come out of each.
    let mut zips: Vec<(String, Vec<u8>)> = Vec::new();
    for f in &todo {
        signed::check_rel_path(&f.path)?;
        let too_big = |n: u64| n > MAX_FILE;
        if too_big(f.size) || f.archive_size.is_some_and(too_big) {
            return Err(format!("{}: more than an update file may be", f.path));
        }
        let data = match (&f.member, &f.archive_sha256, f.archive_size) {
            (Some(member), Some(zsha), Some(zsize)) => {
                if !zips.iter().any(|(u, _)| *u == f.url) {
                    let name = f.url.rsplit('/').next().unwrap_or(&f.url);
                    log(&format!("  downloading {name} ({} KiB)", zsize.div_ceil(1024)));
                    zips.push((f.url.clone(), fetch::get_checked(&f.url, zsize, zsha)?));
                }
                let zip = &zips.iter().find(|(u, _)| *u == f.url).expect("just added").1;
                fetch::zip_member(zip, member, f.size, &f.sha256)?
            }
            (Some(_), _, _) => return Err(format!("{}: comes from a zip with no checksum", f.path)),
            _ => {
                log(&format!("  downloading {} ({} KiB)", f.path, f.size.div_ceil(1024)));
                fetch::get_checked(&f.url, f.size, &f.sha256)?
            }
        };
        got.push((dir.join(&f.path), data));
    }
    drop(zips);
    // 4. Stage.
    let mut staged = Vec::with_capacity(got.len());
    let cleanup = |staged: &[(PathBuf, PathBuf)]| {
        for (_, s) in staged {
            let _ = std::fs::remove_file(s);
        }
    };
    for (dest, data) in &got {
        let s = staged_path(dest);
        if let Err(e) = write_synced(&s, data) {
            cleanup(&staged);
            return Err(e);
        }
        #[cfg(unix)]
        if s.extension().is_some_and(|e| e == "exe") {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&s, std::fs::Permissions::from_mode(0o755));
        }
        staged.push((dest.clone(), s));
    }
    drop(got);
    // 5. The new updater must work, and be the version the manifest says: test each of the
    // release's programs as it will be after the update (staged if it changes, else the installed
    // one). A program left unchanged that reports another version would make every later start
    // offer this release again.
    let exe = opts.current_exe.as_deref();
    for f in files {
        let dest = dir.join(&f.path);
        let name = dest.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
        let running = exe.is_some_and(|e| same_file(&dest, e));
        if !(running || SELF_TESTED.contains(&name.as_str())) {
            continue;
        }
        let after = staged
            .iter()
            .find(|(d, _)| *d == dest)
            .map(|(_, s)| s.clone())
            .unwrap_or(dest.clone());
        if !after.exists() {
            continue; // an optional program the player removed
        }
        if let Err(e) = run_self_test(&after, version) {
            cleanup(&staged);
            return Err(format!(
                "the release's {} failed its self-test, so nothing was installed: {e}",
                f.path
            ));
        }
    }
    // 6. Journal, then swap.
    let journal = Journal {
        swap: staged
            .iter()
            .map(|(d, s)| Swap {
                dest: rel(dir, d),
                staged: rel(dir, s),
            })
            .collect(),
    };
    let text = toml::to_string(&journal).map_err(|e| e.to_string())?;
    write_synced(&dir.join(JOURNAL_FILE), text.as_bytes()).inspect_err(|_| cleanup(&staged))?;
    let restart = swap_all(dir, &journal, exe)?;
    let _ = std::fs::remove_file(dir.join(JOURNAL_FILE));
    Ok(restart)
}

/// Completes an interrupted update. `None`: there was none. `Some(restart)`: done.
fn resume(dir: &Path, opts: &Options) -> Result<Option<bool>, String> {
    let path = dir.join(JOURNAL_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let journal: Journal = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    for s in &journal.swap {
        signed::check_rel_path(&s.dest)?;
        signed::check_rel_path(&s.staged)?;
    }
    (opts.log)("Z-ROX: finishing an interrupted update");
    let restart = swap_all(dir, &journal, opts.current_exe.as_deref())?;
    let _ = std::fs::remove_file(&path);
    Ok(Some(restart))
}

/// Swaps every staged file into place; a swap already done (staged file gone) is skipped, so this
/// can run again after an interruption. Returns whether the running program was replaced.
fn swap_all(dir: &Path, journal: &Journal, exe: Option<&Path>) -> Result<bool, String> {
    let mut restart = false;
    for s in &journal.swap {
        let (dest, staged) = (dir.join(&s.dest), dir.join(&s.staged));
        if !staged.exists() {
            continue;
        }
        let is_program = dest.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) && dest.exists();
        let running = exe.is_some_and(|e| same_file(&dest, e));
        if running || is_program {
            // Keep the program being replaced as `<name>.previous.exe` (and rename the running one
            // aside: Windows lets a running program be renamed, not overwritten).
            let prev = previous_path(&dest);
            let _ = std::fs::remove_file(&prev);
            rename_retry(&dest, &prev)?;
            if let Err(e) = rename_retry(&staged, &dest) {
                let _ = rename_retry(&prev, &dest);
                return Err(e);
            }
            restart |= running;
        } else {
            rename_retry(&staged, &dest)?;
        }
    }
    Ok(restart)
}

/// A rename, retried for a few seconds: virus scanners briefly lock files that were just written.
fn rename_retry(from: &Path, to: &Path) -> Result<(), String> {
    let mut wait = Duration::from_millis(100);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if Instant::now() >= deadline => {
                return Err(format!("cannot move {} to {}: {e}", from.display(), to.display()));
            }
            Err(_) => {
                std::thread::sleep(wait);
                wait = (wait * 2).min(Duration::from_secs(2));
            }
        }
    }
}

/// Writes a file and flushes it to disk, so a power cut can't leave a journal pointing at half a
/// file.
fn write_synced(path: &Path, data: &[u8]) -> Result<(), String> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let mut f = std::fs::File::create(path).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    f.write_all(data)
        .and_then(|()| f.sync_all())
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Runs `exe --self-test` and checks it reports `version`.
fn run_self_test(exe: &Path, version: &str) -> Result<(), String> {
    let (ok, out) = self_test_answer(exe)?;
    let want = self_test_line(version);
    if !ok || !out.lines().any(|l| l.trim() == want) {
        return Err(format!("it answered {:?}, expected {want:?}", out.trim()));
    }
    Ok(())
}

/// The version a program reports for `--self-test` (which also shows it can start).
pub fn version_of(exe: &Path) -> Result<String, String> {
    let (ok, out) = self_test_answer(exe)?;
    let prefix = self_test_line("");
    match out.lines().find_map(|l| l.trim().strip_prefix(prefix.trim_end())) {
        Some(v) if ok && semver::Version::parse(v.trim()).is_ok() => Ok(v.trim().to_string()),
        _ => Err(format!("it answered {:?} to {SELF_TEST_ARG}", out.trim())),
    }
}

/// What `<exe> --self-test` prints, and whether it succeeded.
fn self_test_answer(exe: &Path) -> Result<(bool, String), String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(exe)
        .arg(SELF_TEST_ARG)
        .env(NO_UPDATE_ENV, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot start it: {e}"))?;
    let deadline = Instant::now() + SELF_TEST_TIMEOUT;
    let status = loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("it did not finish".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut out = String::new();
    if let Some(mut o) = child.stdout.take() {
        use std::io::Read;
        let _ = o.read_to_string(&mut out);
    }
    Ok((status.success(), out))
}

/// The program the last update replaced (`<name>.previous.exe` next to `exe`) and its version,
/// when it is there and starts.
pub fn previous_version(exe: &Path) -> Option<(PathBuf, String)> {
    let prev = previous_path(exe);
    if !prev.is_file() || is_previous(exe) {
        return None;
    }
    version_of(&prev).ok().map(|v| (prev, v))
}

/// Goes back to the program the last update replaced, the player's choice: `exe` (running
/// `version`) and its `<name>.previous.exe` swap places, so the player can switch again the same
/// way, and `version` is not offered again as an update (a newer release is). Returns the version
/// now installed as `exe`; start it to use it.
pub fn roll_back(dir: &Path, exe: &Path, version: &str) -> Result<String, String> {
    if is_previous(exe) {
        return Err("this is already the kept earlier version; start the main program to switch".into());
    }
    let prev = previous_path(exe);
    if !prev.is_file() {
        return Err("no earlier version is kept (there is one after Z-ROX has updated itself)".into());
    }
    let other = version_of(&prev).map_err(|e| format!("the kept version ({}) does not start: {e}", prev.display()))?;
    if other == version {
        return Err(format!("the kept version is {version} too: nothing to switch to"));
    }
    let _lock = Lock::take(dir)?;
    let stem = exe.file_stem().unwrap_or_default().to_string_lossy();
    let aside = exe.with_file_name(format!("{stem}.switching.exe"));
    let _ = std::fs::remove_file(&aside);
    // A running program can be renamed (not overwritten): move it aside, the kept one in.
    rename_retry(exe, &aside)?;
    if let Err(e) = rename_retry(&prev, exe) {
        let _ = rename_retry(&aside, exe);
        return Err(e);
    }
    rename_retry(&aside, &prev).map_err(|e| format!("switched to {other}, but {version} stays as {}: {e}", aside.display()))?;
    let mut state = UpdateState::load(dir);
    state.went_back_from = version.to_string();
    // Unsaved, the version left is offered again next time; the switch itself is done.
    let _ = state.save(dir);
    Ok(other)
}

/// The update lock: one file, created exclusively, removed when dropped.
struct Lock(PathBuf);

impl Lock {
    fn take(dir: &Path) -> Result<Self, String> {
        let p = dir.join(LOCK_FILE);
        for _ in 0..2 {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
                Ok(_) => return Ok(Self(p)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let age = std::fs::metadata(&p)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| SystemTime::now().duration_since(t).ok())
                        .unwrap_or_default();
                    if age < STALE_LOCK {
                        return Err("another Z-ROX is updating right now; try again in a moment".into());
                    }
                    let _ = std::fs::remove_file(&p);
                }
                Err(e) => return Err(format!("cannot create {}: {e}", p.display())),
            }
        }
        Err(format!("cannot take the update lock {}", p.display()))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, data: &[u8], keep: bool, optional: bool) -> FileEntry {
        FileEntry {
            path: path.into(),
            url: format!("https://example.invalid/{path}"),
            sha256: sha256_hex(data),
            size: data.len() as u64,
            keep,
            optional,
            member: None,
            archive_sha256: None,
            archive_size: None,
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("zrox-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("mods")).unwrap();
        d
    }

    #[test]
    fn plan_skips_current_kept_and_removed_files() {
        let d = tmp("plan");
        std::fs::write(d.join("same.exe"), b"v2").unwrap();
        std::fs::write(d.join("stale.exe"), b"v1").unwrap();
        std::fs::write(d.join("zrox.toml"), b"mine").unwrap();
        let files = [
            entry("same.exe", b"v2", false, false),
            entry("stale.exe", b"v2", false, false),
            entry("new.txt", b"v2", false, false),
            entry("zrox.toml", b"theirs", true, false),
            entry("mods/deleted.dll", b"v2", false, true),
        ];
        let todo: Vec<_> = plan(&d, &files).iter().map(|f| f.path.as_str()).collect();
        assert_eq!(todo, ["stale.exe", "new.txt"]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn setting_turns_updates_off() {
        let d = tmp("setting");
        assert!(enabled_in(&d));
        std::fs::write(d.join("zrox.toml"), "[zrox]\nupdate = false\n").unwrap();
        assert!(!enabled_in(&d));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn interrupted_swaps_are_completed_and_programs_kept() {
        let d = tmp("resume");
        std::fs::write(d.join("zrox.exe"), b"old program").unwrap();
        std::fs::write(d.join("README.txt"), b"new readme").unwrap(); // already swapped
        std::fs::write(staged_path(&d.join("zrox.exe")), b"new program").unwrap();
        std::fs::write(staged_path(&d.join("mods/a.dll")), b"new mod").unwrap();
        let journal = Journal {
            swap: ["README.txt", "zrox.exe", "mods/a.dll"]
                .iter()
                .map(|p| Swap {
                    dest: p.to_string(),
                    staged: rel(&d, &staged_path(&d.join(p))),
                })
                .collect(),
        };
        std::fs::write(d.join(JOURNAL_FILE), toml::to_string(&journal).unwrap()).unwrap();
        let opts = Options {
            current_exe: None,
            log: |_| {},
            ..Options::default()
        };
        assert_eq!(resume(&d, &opts).unwrap(), Some(false));
        assert_eq!(std::fs::read(d.join("zrox.exe")).unwrap(), b"new program");
        assert_eq!(std::fs::read(d.join("zrox.previous.exe")).unwrap(), b"old program");
        assert_eq!(std::fs::read(d.join("mods/a.dll")).unwrap(), b"new mod");
        assert_eq!(std::fs::read(d.join("README.txt")).unwrap(), b"new readme");
        assert!(!d.join(JOURNAL_FILE).exists());
        assert_eq!(resume(&d, &opts).unwrap(), None, "done once");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_journal_cannot_point_outside() {
        let d = tmp("journal-escape");
        std::fs::write(d.join(JOURNAL_FILE), "[[swap]]\ndest = \"../evil\"\nstaged = \"x\"\n").unwrap();
        let opts = Options {
            current_exe: None,
            log: |_| {},
            ..Options::default()
        };
        assert!(resume(&d, &opts).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn one_updater_at_a_time() {
        let d = tmp("lock");
        let a = Lock::take(&d).unwrap();
        assert!(Lock::take(&d).is_err());
        drop(a);
        assert!(Lock::take(&d).is_ok());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_previous_program_does_not_update() {
        let opts = Options {
            current_exe: Some(PathBuf::from("zrox.previous.exe")),
            log: |_| {},
            ..Options::default()
        };
        assert_eq!(check_and_apply(Path::new("."), &opts).unwrap(), Outcome::Disabled);
        assert_eq!(previous_path(Path::new("x/zrox.exe")), PathBuf::from("x/zrox.previous.exe"));
    }

    /// The whole path against a real http(s) server, with a manifest signed by the release key:
    /// `ZROX_E2E_DIR` is a Z-ROX folder whose `zrox.exe` gets replaced, `ZROX_E2E_URL` the
    /// manifest (`CURL_CA_BUNDLE` can name the server's certificate). `ZROX_E2E_EXPECT` is `ok` or
    /// `refused`.
    #[test]
    #[ignore]
    fn end_to_end() {
        let dir = PathBuf::from(std::env::var("ZROX_E2E_DIR").unwrap());
        let opts = Options {
            manifest_url: std::env::var("ZROX_E2E_URL").unwrap(),
            current_version: "0.0.1".into(),
            current_exe: Some(dir.join("zrox.exe")),
            log: |l| eprintln!("{l}"),
            store: false,
            ask: |_| Decision::Update,
        };
        let r = check_and_apply_forced(&dir, &opts);
        eprintln!("{r:?}");
        match std::env::var("ZROX_E2E_EXPECT").unwrap().as_str() {
            "ok" => assert!(matches!(r, Ok(Outcome::Updated { restart: true, .. }))),
            _ => assert!(r.is_err()),
        }
        assert!(!dir.join(JOURNAL_FILE).exists() && !dir.join(LOCK_FILE).exists());
    }

    #[test]
    fn snooze_is_remembered() {
        let d = tmp("snooze");
        assert_eq!(UpdateState::load(&d).snooze_until, 0);
        UpdateState {
            snooze_until: 42,
            ..Default::default()
        }
        .save(&d)
        .unwrap();
        assert_eq!(UpdateState::load(&d).snooze_until, 42);
        std::fs::write(d.join(STATE_FILE), "garbage = [").unwrap();
        assert_eq!(UpdateState::load(&d).snooze_until, 0, "a broken file just means: ask");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_ab_test_group_is_fixed() {
        let d = tmp("ab");
        let g = ab_group(&d);
        assert_eq!(ab_group(&d), g);
        if crate::ab::system_ab_group().is_none() {
            let stored = UpdateState::load(&d).ab_group;
            assert_eq!(stored, format!("{g:04x}"), "the fallback ab_group is kept");
            UpdateState {
                snooze_until: 9,
                ab_group: stored.clone(),
                ..Default::default()
            }
            .save(&d)
            .unwrap();
            assert_eq!(UpdateState::load(&d).ab_group, stored);
        }
        // Beta off: ab_group is still defined, but active_ab_group is None.
        assert!(!is_beta_tester(&d));
        assert_eq!(active_ab_group(&d), None);
        // Beta on: same ab_group is now active for [[test]] updates.
        set_beta_tester(&d, true).unwrap();
        assert!(is_beta_tester(&d));
        assert_eq!(ab_group(&d), g);
        assert_eq!(active_ab_group(&d), Some(g));
        // Beta off again: ab_group stays the same, active_ab_group returns to None.
        set_beta_tester(&d, false).unwrap();
        assert!(!is_beta_tester(&d));
        assert_eq!(ab_group(&d), g);
        assert_eq!(active_ab_group(&d), None);

        // Saved runtimes (VIctory & custom) persist and select cleanly.
        assert_eq!(selected_runtime(&d), None);
        let v = add_runtime(
            &d,
            "VIctory Dev",
            RuntimeKind::Victory {
                path: r"C:\Tools\victory.exe".into(),
            },
        )
        .unwrap();
        assert_eq!(selected_runtime(&d), Some(v.clone()));
        let c = add_runtime(
            &d,
            "Custom Emu",
            RuntimeKind::Custom {
                command: r#"emu.exe --run "{exe}""#.into(),
            },
        )
        .unwrap();
        assert_eq!(selected_runtime(&d), Some(c.clone()));
        assert_eq!(saved_runtimes(&d).len(), 2);
        select_runtime(&d, None).unwrap();
        assert_eq!(selected_runtime(&d), None);
        select_runtime(&d, Some(&v.id)).unwrap();
        assert_eq!(selected_runtime(&d), Some(v));

        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A stand-in program answering `--self-test` as Z-ROX `version` would.
    #[cfg(unix)]
    fn fake_program(path: &Path, version: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, format!("#!/bin/sh\necho '{}'\n", self_test_line(version))).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_player_can_go_back_and_forth() {
        let d = tmp("rollback");
        let (exe, prev) = (d.join("zrox.exe"), d.join("zrox.previous.exe"));
        fake_program(&exe, "0.1.5");
        assert_eq!(previous_version(&exe), None, "nothing kept yet");
        assert!(roll_back(&d, &exe, "0.1.5").is_err());

        fake_program(&prev, "0.1.5");
        assert!(roll_back(&d, &exe, "0.1.5").is_err(), "the same version is no switch");
        fake_program(&prev, "0.1.4");
        assert_eq!(version_of(&exe).unwrap(), "0.1.5");
        assert_eq!(previous_version(&exe), Some((prev.clone(), "0.1.4".to_string())));
        assert_eq!(roll_back(&d, &exe, "0.1.5").unwrap(), "0.1.4");
        assert_eq!(version_of(&exe).unwrap(), "0.1.4");
        assert_eq!(version_of(&prev).unwrap(), "0.1.5", "the version left is kept, to switch back");
        assert_eq!(UpdateState::load(&d).went_back_from, "0.1.5", "and not offered again");
        assert!(!d.join("zrox.switching.exe").exists() && !d.join(LOCK_FILE).exists());

        // The same way forward again.
        assert_eq!(roll_back(&d, &exe, "0.1.4").unwrap(), "0.1.5");
        assert_eq!(version_of(&exe).unwrap(), "0.1.5");
        // The kept program itself doesn't switch.
        assert!(roll_back(&d, &prev, "0.1.4").is_err());
        assert_eq!(previous_version(&prev), None);

        // A kept program that doesn't start is not switched to.
        std::fs::write(&prev, "not a program").unwrap();
        assert!(previous_version(&exe).is_none());
        assert!(roll_back(&d, &exe, "0.1.5").is_err());
        assert_eq!(version_of(&exe).unwrap(), "0.1.5", "nothing moved");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_snoozed_check_skips_without_asking() {
        let d = tmp("snoozed");
        UpdateState {
            snooze_until: i64::MAX as u64,
            ..Default::default()
        }
        .save(&d)
        .unwrap();
        let opts = Options {
            manifest_url: "https://example.invalid/never-fetched".into(),
            current_exe: None,
            log: |_| {},
            store: false,
            ask: |_| panic!("asked while snoozed"),
            ..Options::default()
        };
        assert_eq!(run(&d, &opts, true).unwrap(), Outcome::Skipped);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn self_test_line_matches() {
        assert_eq!(self_test("1.2.3").unwrap(), self_test_line("1.2.3"));
        assert!(self_test("junk").is_err());
    }
}
