//! The dispatcher behind the hook. Z-ROX hooks the game's cheat-input handler to run trainer
//! actions: on the first call it sets up, then on every call it reads the keyboard, detects hotkey
//! presses and runs the actions they are bound to, before the handler itself runs.
//!
//! **Threads.** The game runs the cheat-input handler as a job on any of its worker threads (about
//! eight; measured in the game), about 30 times a second in all. Engine calls are made on one of
//! them at a time, the *home* thread: presses seen on other threads are queued and run on its next
//! call. When the home thread hasn't called for [`HOME_STALE_MS`], the next thread to call becomes
//! home. Menu input can move the home to its current worker immediately when running from the
//! cheat-input hook. A queued press is dropped
//! only if no thread calls for [`QUEUED_PRESS_MAX_AGE_MS`] (e.g. while the game loads).

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{RefCell, UnsafeCell};
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use zrox_rt::config::{Config, Settings};
use zrox_rt::keys::{self, Hotkeys, Key, KeyPresses, KeyState};
use zrox_rt::ui;
use zrox_rt::layout::Link;
use zrox_rt::{link, log, sys};

use crate::events::{Args, ExportError, ExportInfo, Export, GameEvent, ModEvent};
use crate::game::State;
use zrox_rt::bus;
use crate::menu::{Event, Input, Menu, MenuHandler, Row, RowKind, View};
use crate::{Error, Game, Mod};

/// The menu movie (see `menu/Menu.hx`).
static MENU_MOVIE: &[u8] = include_bytes!("../menu/menu.gfx");

const CONFIG_FILE: &str = "VITrainer.toml";
const LEGACY_CONFIG_FILE: &str = "zrox.toml";
const LOG_FILE: &str = "VITrainer.log";
/// Where the log goes when neither `zrox.log_path` nor the game's own folder is known: the host
/// process's current folder.
const HOST_LOG_FILE: &str = "VITrainer.log";
/// Where 1.0 and 1.1 kept saved settings on the PC they were built on (a fixed path): read once to
/// move them into the per-user data folder.
const OLD_FIXED_DATA_DIR: &str = "G:\\Games\\Grand Theft Auto VI\\AMERICAS\\VITrainer_data\\";
const MAX_CONFIG_FILE: usize = 64 * 1024;
/// A press queued on another thread is dropped if the home thread doesn't come by within this.
pub const QUEUED_PRESS_MAX_AGE_MS: u64 = 2000;
/// How many home-thread moves get a log line.
const HOME_MOVES_LOGGED: u32 = 5;
/// If the home thread hasn't called for this long, the next thread to call becomes home.
pub const HOME_STALE_MS: u64 = 500;
/// How many distinct foreign thread ids get a log line.
const FOREIGN_THREADS_LOGGED: usize = 8;

/// Which calls may touch the engine: only those on the home thread.
pub(crate) struct ThreadGate {
    home: u32,
    /// When the home thread last called.
    home_seen: u64,
    /// How many times the home thread moved (for the log).
    pub(crate) moves: u32,
    /// `(action, pressed at ms)` seen on other threads.
    queued: Vec<(usize, u64)>,
    foreign_seen: Vec<u32>,
}

/// What a call should do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Admit {
    /// On the home thread: run these actions (queued ones first) and service pending work.
    Run(Vec<usize>),
    /// On another thread: don't touch the engine. `new_thread` is set the first time a thread id is
    /// seen (up to a limit), for the log.
    Defer { new_thread: bool },
}

impl ThreadGate {
    pub(crate) fn new(home: u32) -> Self {
        Self {
            home,
            home_seen: 0,
            moves: 0,
            queued: Vec::new(),
            foreign_seen: Vec::new(),
        }
    }

    pub(crate) fn admit(&mut self, thread: u32, now: u64, fired: Vec<usize>, menu_pending: bool) -> (Admit, usize) {
        let mut dropped = 0;
        if menu_pending && self.home != SCRIPT_THREAD {
            // BUSY serializes the workers. Serve the menu on the worker that picked up the
            // input instead of waiting for the game to schedule another job on the old one.
            self.home = thread;
        } else if thread != self.home && now.saturating_sub(self.home_seen) > HOME_STALE_MS {
            // The game stopped running the handler on the home thread (it schedules the job on any
            // worker): this thread takes over, so presses don't wait.
            self.home = thread;
            self.moves += 1;
        }
        if thread == self.home {
            self.home_seen = now;
        }
        if thread != self.home {
            for i in fired {
                if !self.queued.iter().any(|&(q, _)| q == i) {
                    self.queued.push((i, now));
                }
            }
            let new_thread = !self.foreign_seen.contains(&thread) && self.foreign_seen.len() < FOREIGN_THREADS_LOGGED;
            if new_thread {
                self.foreign_seen.push(thread);
            }
            return (Admit::Defer { new_thread }, dropped);
        }
        let mut run = Vec::new();
        for (i, at) in self.queued.drain(..) {
            if now.saturating_sub(at) > QUEUED_PRESS_MAX_AGE_MS {
                dropped += 1;
            } else if !run.contains(&i) {
                run.push(i);
            }
        }
        for i in fired {
            if !run.contains(&i) {
                run.push(i);
            }
        }
        (Admit::Run(run), dropped)
    }
}

struct Runtime {
    m: Mod,
    handlers: crate::events::Handlers,
    watcher: crate::events::Watcher,
    hotkeys: Hotkeys,
    settings: Settings,
    gate: ThreadGate,
    state: RefCell<State>,
    /// Actions waiting for a model: `(action index, first attempt ms)`.
    retries: Vec<(usize, u64)>,
    /// The mod's start hooks, until the player is first in the game.
    on_start: Vec<crate::registry::StartFn>,
    /// The mod's unload hooks (hot reload, see [`unload`]).
    on_unload: Vec<crate::registry::StartFn>,
    menu: Option<MenuRuntime>,
    images: ImageRuntime,
}

enum Phase {
    Uninit,
    Running(Box<Runtime>),
    Off,
}

/// Only touched inside the hook, by one thread at a time: `BUSY` keeps out concurrent and
/// re-entrant calls (its acquire/release orders the accesses).
struct MainThread(UnsafeCell<Phase>);
unsafe impl Sync for MainThread {}

static PHASE: MainThread = MainThread(UnsafeCell::new(Phase::Uninit));
static BUSY: AtomicBool = AtomicBool::new(false);

/// The mod's exports. Reached only with `BUSY` held: from the mod's own calls (inside `dispatch`)
/// or from another mod's call ([`bus_call`] takes `BUSY`). An export runs with its closure taken
/// out, so a call back into it is refused instead of re-entering it.
struct ExportTable(UnsafeCell<Vec<Export>>);
unsafe impl Sync for ExportTable {}
static EXPORTS: ExportTable = ExportTable(UnsafeCell::new(Vec::new()));

/// Runs this mod's export `name` (the caller holds `BUSY`).
pub(crate) fn run_export(g: &Game<'_>, name: &str, args: &Args) -> Result<Args, ExportError> {
    // SAFETY: BUSY is held (see `EXPORTS`); no reference into the table is kept across the call.
    let run = unsafe {
        let t = &mut *EXPORTS.0.get();
        let e = t.iter_mut().find(|e| e.name == name).ok_or(ExportError::Missing)?;
        e.run.take().ok_or(ExportError::Running)?
    };
    let mut run = run;
    let from = g.state.borrow().profiler.actions.then(crate::profile::now_us);
    let r = run(g, args);
    if let Some(t) = from {
        let us = crate::profile::now_us().saturating_sub(t);
        g.state.borrow_mut().profiler.add(&alloc::format!("command:{name}"), us);
    }
    // SAFETY: as above.
    unsafe {
        if let Some(e) = (*EXPORTS.0.get()).iter_mut().find(|e| e.name == name) {
            e.run = Some(run);
        }
    }
    r.map_err(|e| ExportError::Failed(alloc::format!("{e}")))
}

/// This mod's exports, listed as the bus lists them (for a mod without a bus).
pub(crate) fn local_exports(module: &str) -> Vec<ExportInfo> {
    // SAFETY: BUSY is held by the caller (inside an action).
    unsafe { &*EXPORTS.0.get() }
        .iter()
        .map(|e| ExportInfo {
            module: module.into(),
            kind: e.kind,
            name: e.name.clone(),
            help: e.help.clone(),
            running: true,
        })
        .collect()
}

/// This mod's entry on the bus: another mod calls one of our exports (see `zrox_rt::bus::CallFn`).
unsafe extern "C" fn bus_call(_kind: u32, name: *const u8, name_len: usize, args: *const u8, args_len: usize, out: *mut u8, out_cap: usize, out_len: *mut usize) -> i32 {
    *out_len = 0;
    if BUSY.swap(true, Ordering::Acquire) {
        return bus::CALL_BUSY; // running on another thread now, or this is a call back into us
    }
    let code = (|| {
        let Phase::Running(rt) = &*PHASE.0.get() else { return (bus::CALL_NOT_RUNNING, Vec::new()) };
        let Ok(name) = core::str::from_utf8(core::slice::from_raw_parts(name, name_len)) else { return (bus::CALL_NO_EXPORT, Vec::new()) };
        let Some(args) = Args::decode(core::slice::from_raw_parts(args, args_len)) else { return (bus::CALL_BAD_ARGS, Vec::new()) };
        if rt.state.try_borrow_mut().is_err() {
            return (bus::CALL_BUSY, Vec::new());
        }
        let game = Game::new(&rt.state, sys::now_ms());
        match run_export(&game, name, &args) {
            Ok(r) => (bus::CALL_OK, r.encode()),
            Err(ExportError::Missing) => (bus::CALL_NO_EXPORT, Vec::new()),
            Err(ExportError::Running) => (bus::CALL_BUSY, Vec::new()),
            Err(ExportError::Failed(m)) => (bus::CALL_FAILED, m.into_bytes()),
        }
    })();
    BUSY.store(false, Ordering::Release);
    let (code, bytes) = code;
    if bytes.len() > out_cap {
        if code == bus::CALL_FAILED {
            let n = out_cap.min(bytes.len());
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), out, n);
            *out_len = n;
            return code;
        }
        return bus::CALL_TOO_LARGE;
    }
    core::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len());
    *out_len = bytes.len();
    code
}

/// Actions asked for by name from outside the mod ([`queue_action`]), run on the home thread.
static NAMED: sys::Mutex<Vec<String>> = sys::Mutex::new(Vec::new());
/// Set when [`NAMED`] may hold something, so the hook doesn't take the lock on every call.
static NAMED_ANY: AtomicBool = AtomicBool::new(false);

/// Queues one of the mod's actions by name; it runs on the next hook call on the home thread, as
/// if its hotkey had been pressed (its errors go to the mod's log). The exported
/// `zrox_queue_action` calls this. Returns 0 when queued, -1 for a name the mod didn't register,
/// -2 when the mod isn't running (not linked, or `zrox.enabled = false`), -3 before the mod's
/// first hook call (nothing set up yet: try again later), -4 for a name that isn't UTF-8.
pub fn queue_action(name: &[u8]) -> i32 {
    let Ok(name) = core::str::from_utf8(name) else { return -4 };
    if !link::is_linked() {
        return -3; // also: no imports yet, so not even the lock below can be taken
    }
    if !BUSY.swap(true, Ordering::Acquire) {
        // SAFETY: BUSY is held.
        let known = match unsafe { &*PHASE.0.get() } {
            Phase::Uninit => Err(-3),
            Phase::Off => Err(-2),
            Phase::Running(rt) => Ok(rt.m.actions.iter().any(|a| a.name == name)),
        };
        BUSY.store(false, Ordering::Release);
        match known {
            Err(code) => return code,
            Ok(false) => return -1,
            Ok(true) => {}
        }
    }
    // Called from inside the hook (BUSY was taken): queue it, the name is checked when it runs.
    NAMED.lock().push(name.into());
    NAMED_ANY.store(true, Ordering::Release);
    0
}

/// Set by [`request_unload`]: [`dispatch`] stops the mod once the current hook call is done.
static UNLOAD_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Stops the mod ([`unload`]) right after the hook call in progress: for a mod that unloads itself
/// from its own menu or an action (it runs inside the hook, so it can't wait for itself).
pub(crate) fn request_unload() {
    UNLOAD_REQUESTED.store(true, Ordering::Release);
}

/// How long [`unload`] waits for a hook call in progress on another thread.
const UNLOAD_WAIT_MS: u32 = 250;

/// Stops the mod for good, because a hot-reload host replaces it with a rebuilt copy (or its DLL
/// was removed): runs its unload hooks ([`Mod::on_unload`]), closes its menu, hides its images,
/// withdraws its exports, and from then on every hook call passes straight through. The exported
/// `zrox_unload` calls this. Returns 0 when the mod was running and is stopped now, 1 when it
/// wasn't running (never started, or `zrox.enabled = false`), -1 when a hook call on another thread
/// didn't finish in time (the host stops calling the mod anyway, so it never runs again).
pub fn unload() -> i32 {
    if !link::is_linked() {
        return 1;
    }
    // The game's command back to its own code first: this copy stops ticking in the scripts.
    zrox_rt::script_tick::uninstall();
    zrox_rt::cam_guard::uninstall();
    zrox_rt::cam_smooth::uninstall();
    zrox_rt::postfx_guard::uninstall();
    zrox_rt::focus::uninstall();
    zrox_rt::engine::files::timecycle_restore_modifier();
    zrox_rt::engine::files::timecycle_unskip_all();
    let mut waited = 0;
    while BUSY.swap(true, Ordering::Acquire) {
        if waited >= UNLOAD_WAIT_MS {
            return -1;
        }
        sys::sleep_ms(1);
        waited += 1;
    }
    // SAFETY: BUSY is held.
    let phase = unsafe { &mut *PHASE.0.get() };
    let code = match core::mem::replace(phase, Phase::Off) {
        Phase::Running(mut rt) => {
            rt.unload(sys::now_ms());
            // Not dropped: the game may still hold what the runtime made (a movie's bytes, a scene),
            // and the image stays mapped anyway.
            core::mem::forget(rt);
            0
        }
        Phase::Uninit | Phase::Off => 1,
    };
    BUSY.store(false, Ordering::Release);
    code
}

/// What a hot-reload host ([`crate::hot`]) runs on every hook call, after the mod's own dispatch:
/// an `fn()` as `usize` (0: none).
static HOST_STEP: AtomicUsize = AtomicUsize::new(0);

/// Makes `f` run on every hook call of this mod, outside its dispatcher lock.
pub(crate) fn set_host_step(f: fn()) {
    HOST_STEP.store(f as usize, Ordering::Release);
}

/// The tick the game's scripts run (see `zrox_rt::script_tick`): one step of the runtime, inside
/// a running script.
fn script_tick() {
    if BUSY.swap(true, Ordering::Acquire) {
        return;
    }
    // SAFETY: BUSY is held.
    let phase = unsafe { &mut *PHASE.0.get() };
    if let Phase::Running(rt) = phase {
        rt.step(sys::now_ms());
    }
    BUSY.store(false, Ordering::Release);
    if UNLOAD_REQUESTED.swap(false, Ordering::AcqRel) {
        let code = unload();
        crate::log!("unloaded from the menu ({code}); the game no longer runs this copy");
    }
}

/// The thread id the gate gives the scripts' tick (scripts run on several OS threads).
const SCRIPT_THREAD: u32 = u32::MAX;

/// Entry from the hook. `register` is the mod's registration function.
///
/// # Safety
/// `link` must be the mod's exported link block; call only from the hook entry.
pub unsafe fn dispatch(link: *const Link, register: fn(&mut Mod), name: &str, version: &str) {
    if BUSY.swap(true, Ordering::Acquire) {
        return; // another thread is inside, or re-entered from inside an action
    }
    let phase = &mut *PHASE.0.get();
    match phase {
        Phase::Uninit => {
            link::install(link);
            *phase = init(register, name, version);
        }
        Phase::Running(rt) => rt.step(sys::now_ms()),
        Phase::Off => {}
    }
    BUSY.store(false, Ordering::Release);
    if UNLOAD_REQUESTED.swap(false, Ordering::AcqRel) {
        let code = unload();
        crate::log!("unloaded from the menu ({code}); the game no longer runs this copy");
    }
    let host = HOST_STEP.load(Ordering::Acquire);
    if host != 0 {
        // SAFETY: only `set_host_step` stores here, an `fn()`.
        let f: fn() = core::mem::transmute(host);
        f();
    }
}

fn init(register: fn(&mut Mod), name: &str, version: &str) -> Phase {
    if !link::is_linked() {
        // A mod image that was never patched in: stay out of the way.
        return Phase::Off;
    }
    let mut problems: Vec<String> = Vec::new();
    let (mut cfg, p) = Config::parse(core::str::from_utf8(link::config_text()).unwrap_or(""));
    problems.extend(p.iter().map(|p| alloc::format!("embedded config {p}")));
    let dir = sys::exe_dir();
    let file = sys::read_file(&sys::WidePath::join(&[&dir], CONFIG_FILE), MAX_CONFIG_FILE)
        .or_else(|| sys::read_file(&sys::WidePath::join(&[&dir], LEGACY_CONFIG_FILE), MAX_CONFIG_FILE));
    // The keys the player set themselves (their config file, then their saved settings): kept as
    // they are under larp, where the built-in ones move off larp's own keys.
    let mut player_keys: Vec<String> = Vec::new();
    if let Some(text) = &file {
        let (c, p) = Config::parse(&String::from_utf8_lossy(text));
        problems.extend(p.iter().map(|p| alloc::format!("{CONFIG_FILE} {p}")));
        player_keys.extend(c.section(zrox_rt::config::SECTION_KEYS).iter().map(|(k, _)| String::from(*k)));
        cfg.merge(c);
    }
    let (settings, bad) = Settings::from_config(&cfg);
    problems.extend(bad);
    // One of several mods: each logs to its own file, `mods\<name>.log`.
    let (index, count) = link::slot();
    let log_path = if count > 1 {
        sys::WidePath::join(&[&dir], &alloc::format!("mods\\{name}.log"))
    } else {
        sys::WidePath::join(&[&dir], LOG_FILE)
    };
    log::init(settings.log_file.then_some(&log_path));
    // The log the player can find: through the host's own file functions (VIctory redirects the
    // game's), appended to. `zrox.log_path` in the settings changes where.
    // The game's own folder on this PC (wherever the player installed it), from the loader.
    // SAFETY: the game's image base; a read of the process's loader list.
    let game_dir = unsafe { zrox_rt::win32::module_path(link::game_base()) }
        .and_then(|p| p.rfind('\\').map(|i| String::from(&p[..=i])));
    let host_log = match cfg.get("zrox.log_path") {
        Some(p) => String::from(p),
        None => game_dir.as_ref().map_or_else(|| String::from(HOST_LOG_FILE), |d| alloc::format!("{d}VITrainer.log")),
    };
    let host_ok = log::init_host(&host_log);
    crate::log!("================ VITrainer started ================");
    crate::log!("log: {} {host_log}", if host_ok { "writing to" } else { "could not open" });
    // Saved settings and the store: in the player's own app-data folder, the same for every Larp
    // build and game folder (through the host's own file functions too). Older builds kept them
    // next to the game; those are moved over the first time they're read.
    let beside_log = host_log.rfind('\\').map(|i| alloc::format!("{}VITrainer_data\\", &host_log[..=i]));
    let data_dir = match cfg.get("zrox.data_dir") {
        Some(d) => String::from(d),
        None => match zrox_rt::win32::env_var("LOCALAPPDATA") {
            Some(app) if !app.is_empty() => alloc::format!("{}\\VITrainer\\data\\", app.trim_end_matches('\\')),
            _ => beside_log.clone().unwrap_or_default(),
        },
    };
    let mut legacy: Vec<String> = Vec::new();
    for d in [game_dir.as_ref().map(|g| alloc::format!("{g}VITrainer_data\\")), beside_log, Some(String::from(OLD_FIXED_DATA_DIR))].into_iter().flatten() {
        if !d.eq_ignore_ascii_case(&data_dir) && !legacy.iter().any(|l| l.eq_ignore_ascii_case(&d)) {
            legacy.push(d);
        }
    }
    zrox_rt::win32::set_data_dir(&data_dir);
    zrox_rt::win32::set_legacy_data_dirs(legacy);
    crate::log!("data: saved settings go to {data_dir}");
    crate::log!(
        "VITrainer runtime {} loaded {name} {version} (mod {} of {count}); game timestamp {:#010x}",
        env!("CARGO_PKG_VERSION"),
        index + 1,
        link::game_timestamp()
    );
    crate::log!(
        "config: embedded {} bytes, {CONFIG_FILE} {}",
        link::config_text().len(),
        if file.is_some() { "read" } else { "not found" }
    );
    if !settings.enabled {
        crate::log!("Trainer disabled in settings");
        return Phase::Off;
    }

    // Settings the mod saved (`mods\<package>\settings.toml`) win over the rest.
    let (saved, bad) = crate::storage::load_saved(name);
    problems.extend(bad);
    if !saved.is_empty() {
        crate::log!("config: {} saved setting(s) read from mods\\{name}\\{}", saved.len(), crate::storage::SETTINGS_FILE);
    }
    player_keys.extend(saved.section(zrox_rt::config::SECTION_KEYS).iter().map(|(k, _)| String::from(*k)));
    cfg.merge(saved.clone());
    let merged = cfg.clone();
    let in_scripts_setting = cfg.get("zrox.in_scripts").map(|v| v.trim().to_ascii_lowercase());
    let mut m = Mod::new(cfg);
    m.player_keys = player_keys;
    m.info.name = name.into();
    m.info.version = version.into();
    register(&mut m);
    {
        let i = &m.info;
        let by = if i.author.is_empty() { String::new() } else { alloc::format!(" by {}", i.author) };
        let url = if i.url.is_empty() { String::new() } else { alloc::format!(" ({})", i.url) };
        crate::log!("mod: {} {}{by}{url}{}{}", i.name, i.version, if i.description.is_empty() { "" } else { ": " }, i.description);
    }
    problems.append(&mut m.problems);
    // zrox.toml is read by every mod: with others linked, `[keys]` lines for their actions are
    // not this mod's mistakes.
    let (hotkeys, bad) = m.bindings(count == 1);
    problems.extend(bad);
    for p in &problems {
        crate::log!("config: {p}");
    }
    for (i, a) in m.actions.iter().enumerate() {
        match hotkeys.binding(i) {
            Some(c) => crate::log!("action `{}` on {c}", a.name),
            None => crate::log!("action `{}` (unbound)", a.name),
        }
    }
    let home = sys::thread_id();
    crate::log!("running actions on thread {home} (the thread of the first cheat-input call)");
    let mut m = m;
    let menu = m.menu.take();
    let mut state = State::with_model_wait(settings.model_wait_ms);
    state.info = m.info.clone();
    state.storage = crate::storage::Storage::new(name, merged, saved);
    state.profiler.report_ms = settings.profile_ms;
    state.profiler.actions = settings.profile_actions;
    let on_start = core::mem::take(&mut m.on_start);
    let on_unload = core::mem::take(&mut m.on_unload);
    state.events.zones = core::mem::take(&mut m.zones);
    let handlers = core::mem::take(&mut m.handlers);
    let exports = core::mem::take(&mut m.exports);
    let listed: Vec<(u8, String, String)> = exports.iter().map(|e| (e.kind, e.name.clone(), e.help.clone())).collect();
    // SAFETY: BUSY is held (we are inside `dispatch`).
    unsafe { *EXPORTS.0.get() = exports };
    match bus::Bus::open() {
        Ok(mut b) => {
            let now = sys::now_ms();
            let slot = if bus::is_trainer_name(name) {
                if b.mods(now).iter().any(|(other, _, run)| *run && bus::is_trainer_name(other)) {
                    crate::log!("VITrainer is already running; this copy will stay inactive");
                    return Phase::Off;
                }
                match b.register_exclusive(bus::TRAINER_NAME, version, bus_call, now) {
                    Ok(slot) => slot,
                    Err(()) => {
                        crate::log!("VITrainer is already running; this copy will stay inactive");
                        return Phase::Off;
                    }
                }
            } else {
                b.register(name, version, bus_call, now)
            };
            match slot {
                Some((slot, generation)) => {
                    let list: Vec<(u8, &str, &str)> = listed.iter().map(|(k, n, h)| (*k, n.as_str(), h.as_str())).collect();
                    let n = b.set_exports(&list);
                    if n < list.len() {
                        crate::log!("bus: only {n} of {} exports fit", list.len());
                    }
                    let others = b.mods(sys::now_ms()).iter().filter(|(n, _, run)| *run && n != name).count();
                    crate::log!("bus: at {:#x}, mod slot {slot} (generation {generation}), {n} export(s); {others} other mod(s) running", b.address());
                    state.events.seen = b.next_seq();
                    state.events.bus = Some(b);
                }
                None => crate::log!("bus: every mod slot is taken; events and exports stay inside this mod"),
            }
        }
        Err(e) => crate::log!("bus: not available ({e:?}); events and exports stay inside this mod"),
    }
    // Actions run inside the game's scripts (where every script command works) once a script
    // calls the detoured command; until then, and whenever scripts stop calling, from the input
    // handler as before. `zrox.in_scripts = false` keeps them in the input handler.
    let in_scripts = !matches!(in_scripts_setting.as_deref(), Some("false" | "0" | "off" | "no"));
    state.run_in_scripts = in_scripts;
    if in_scripts {
        // SAFETY: inside the hook, in a verified game; `script_tick` is a plain fn of this image.
        match unsafe { zrox_rt::script_tick::install(script_tick) } {
            Ok(how) => crate::log!("scripts: actions will run inside the game's scripts ({how})"),
            Err(e) => crate::log!("scripts: can't run inside the game's scripts ({e}); actions run from the input handler"),
        }
    } else {
        crate::log!("scripts: zrox.in_scripts = false: actions run from the input handler");
    }
    Phase::Running(Box::new(Runtime {
        m,
        handlers,
        watcher: Default::default(),
        hotkeys,
        settings,
        gate: ThreadGate::new(home),
        state: RefCell::new(state),
        retries: Vec::new(),
        on_start,
        on_unload,
        menu: menu.map(|(index, handler)| MenuRuntime::new(index, handler)),
        images: ImageRuntime::default(),
    }))
}

impl Runtime {
    /// Stops the mod ([`unload`]): its unload hooks, then everything it shows on screen.
    fn unload(&mut self, now: u64) {
        crate::log!("unloading: a hot-reload host stops this copy of the mod");
        let game = Game::new(&self.state, now);
        for mut f in core::mem::take(&mut self.on_unload) {
            if let Err(e) = f(&game) {
                crate::log!("unload hook failed: {e}");
            }
        }
        crate::appearance::release_owned(&game);
        if let Some(mr) = &mut self.menu {
            if mr.prompt.take().is_some() {
                self.state.borrow_mut().prompt_open = false;
            }
            mr.menu.close();
            mr.queued.clear();
            mr.render("");
        }
        if let Some(p) = pad_share::page(now) {
            pad_share::set_open(p, false);
        }
        self.images.render(String::new());
        if let Some(mut bus) = self.state.borrow_mut().events.bus.take() {
            bus.unregister();
        }
        crate::log!("unloaded");
    }

    fn step(&mut self, now: u64) {
        if zrox_rt::script_tick::in_tick() && !self.state.borrow().run_in_scripts {
            return; // turned off: the input handler runs everything
        }
        if let Some(b) = &self.state.borrow().events.bus {
            b.beat(now);
        }
        // Reading the key table is safe on any thread; edges are tracked here, so it doesn't matter
        // how often the handler runs per keyboard update.
        let table = keys::read_keyboard();
        let mut fired = self.hotkeys.poll_at(&table, now);
        if NAMED_ANY.swap(false, Ordering::Acquire) {
            for name in core::mem::take(&mut *NAMED.lock()) {
                match self.m.actions.iter().position(|a| a.name == name) {
                    Some(i) if !fired.contains(&i) => fired.push(i),
                    Some(_) => {}
                    None => crate::log!("no action `{name}` to run"),
                }
            }
        }
        if let Some(mr) = &mut self.menu {
            // The controller: RB + D-pad left opens and closes the menu; while it is open the
            // D-pad, A, B, LB and RB drive it and are kept from the game (read first, then blocked).
            let open = mr.menu.is_open();
            let backspace = table.is_down(Key::Backspace);
            let was_owned = mr.backspace_owned;
            mr.backspace_owned = backspace && (open || was_owned);
            if was_owned || mr.backspace_owned {
                for control in BACKSPACE_GAME_ACTIONS {
                    crate::controls::disable_raw(control);
                }
            }
            crate::menu::OPEN.store(open, core::sync::atomic::Ordering::Relaxed);
            let page = pad_share::page(now);
            // Without the shared page, the controller is read from Windows (XInput) when it can
            // be: the game's own reading of a control says "up" while the control is disabled, so
            // the menu could not see the buttons it keeps from the game.
            let host = if page.is_none() { host_pad::menu_buttons(now) } else { None };
            let held = match (page, host) {
                (Some(p), _) => pad_share::menu_buttons(p),
                (None, Some(b)) => b,
                (None, None) => pad_buttons(&table),
            } & !keyboard_pad_aliases(&table);
            if let Some(p) = page {
                pad_share::set_open(p, open);
            }
            let menu_keys = MenuKeyboard(&table);
            let held = mr.vertical.filter_pad(&menu_keys, held, now);
            let (toggle, pad_keys) = mr.pad.poll(held, now, &mr.menu, mr.queued.is_empty());
            // Which the menu is being driven with: the controller (any of its menu buttons) or the
            // keyboard (the menu keys, or F4).
            if held != 0 {
                mr.pad.keyboard = false;
            } else if MENU_KEYS.iter().any(|&k| menu_keys.is_down(k)) {
                mr.pad.keyboard = true;
            }
            if open && mr.pad.keyboard {
                // On the keyboard only the menu's own keys (arrows, Enter, Backspace, Esc) are kept
                // from the game: everything else on the keyboard and mouse still plays.
                for c in KEYBOARD_BLOCKED {
                    crate::controls::disable_raw(c);
                }
            } else if open {
                if page.is_some() {
                    // The host masks the menu buttons on the physical controller. A second pass
                    // over the whole action table can still suppress shared RT, LT and Y bindings.
                    for c in HOST_PAD_BLOCKED {
                        crate::controls::disable_raw(c);
                    }
                } else {
                    for c in GAME_ACTIONS_BLOCKED {
                        crate::controls::disable_raw(c);
                    }
                    let reading_game = host.is_none();
                    for c in all_controls().filter(|&c| block_game_control(c, reading_game)) {
                        crate::controls::disable_raw(c);
                    }
                    // When falling back to game input the menu must still be able to read its keys.
                    if !reading_game {
                        for c in PAD_BLOCKED {
                            crate::controls::disable_raw(c);
                        }
                    }
                }
                if !mr.pad.blocking {
                    mr.pad.blocking = true;
                    let how = match (page, host) {
                        (Some(_), _) => "the host holds them back; trainer leaves RT, LT and Y to the game",
                        (None, Some(_)) => "read through XInput, game controls disabled",
                        (None, None) => "read from the game; the game's actions on them disabled",
                    };
                    crate::log!("pad: the D-pad, A, B, LB and RB drive the menu ({how})");
                }
            } else {
                mr.pad.blocking = false;
            }
            if toggle {
                crate::log!("pad: RB + left: {} the menu", if open { "closing" } else { "opening" });
            }
            if toggle && !fired.contains(&mr.index) {
                fired.push(mr.index);
            }
            if mr.menu.is_open() {
                // The menu takes the keyboard: collect its presses (on any thread), and let only the
                // menu's own key through as a hotkey.
                let shift = table.is_down(Key::Shift);
                for key in pad_keys {
                    mr.vertical.note_pad(key, now);
                    mr.queued.push((key, false));
                }
                for (key, repeated) in mr.presses.poll_repeating(&menu_keys, now, &[Key::Backspace]) {
                    if repeated {
                        // A held Backspace keeps erasing while there is text left (counting the
                        // erases still queued), and never goes back a page.
                        let left = mr.menu.page().and_then(|p| p.search.as_ref()).map_or(0, |s| s.chars().count());
                        let queued = mr.queued.iter().filter(|(k, _)| *k == Key::Backspace).count();
                        if left > queued {
                            mr.queued.push((key, shift));
                        }
                    } else if mr.vertical.accept_keyboard(key, now) {
                        mr.queued.push((key, shift));
                    }
                }
                fired.retain(|&i| i == mr.index);
            }
        }
        let in_script = zrox_rt::script_tick::in_tick();
        if !in_script && self.state.borrow().run_in_scripts && !zrox_rt::script_tick::active(now) {
            // SAFETY: inside the hook, in a verified game; `script_tick` is a plain fn of this image.
            if let Some(how) = unsafe { zrox_rt::script_tick::ensure(script_tick, now) } {
                crate::log!("scripts: back inside the game's scripts ({how})");
            }
        }
        let thread = if in_script { SCRIPT_THREAD } else { sys::thread_id() };
        if in_script && self.gate.home != SCRIPT_THREAD {
            // The scripts take over: from now on the input handler only collects presses for them
            // (and takes over again if they stop calling).
            self.gate.home = SCRIPT_THREAD;
            self.gate.home_seen = now;
            static LOGGED: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
            if LOGGED.fetch_add(1, Ordering::Relaxed) < 5 {
                crate::log!("scripts: actions now run inside the game's scripts (script id {})", zrox_rt::script_tick::anchor());
            }
        }
        let menu_pending = self.menu.as_ref().is_some_and(|mr| {
            fired.contains(&mr.index) || !mr.queued.is_empty() || (mr.menu.is_open() && mr.shown.is_none())
        });
        let moves = self.gate.moves;
        let (admit, dropped) = self.gate.admit(thread, now, fired, menu_pending);
        if self.gate.moves != moves && self.gate.moves <= HOME_MOVES_LOGGED {
            crate::log!("actions now run on thread {thread} (the previous one stopped calling)");
        }
        if dropped > 0 {
            crate::log!("dropped {dropped} hotkey press(es) queued on another thread for over {QUEUED_PRESS_MAX_AGE_MS} ms");
        }
        let run = match admit {
            Admit::Defer { new_thread } => {
                if new_thread {
                    crate::log!("the cheat-input handler also ran on thread {thread}; presses seen there are queued for the home thread");
                }
                return;
            }
            Admit::Run(run) => run,
        };

        self.state.borrow_mut().service(now);
        if !self.on_start.is_empty() && zrox_rt::engine::local_ped() != 0 {
            let game = Game::new(&self.state, now);
            for mut f in core::mem::take(&mut self.on_start) {
                if let Err(e) = f(&game) {
                    crate::log!("start hook failed: {e}");
                }
            }
        }
        let timers_from = self.profiling().then(crate::profile::now_us);
        crate::schedule::run_due(&self.state, now);
        if !self.handlers.is_empty() {
            self.deliver(now);
        }
        if let Some(t) = timers_from {
            self.state.borrow_mut().profiler.add("timers", crate::profile::now_us().saturating_sub(t));
        }
        let retries = core::mem::take(&mut self.retries);
        for (i, since) in retries {
            self.run(i, since, now);
        }
        let menu_index = self.menu.as_ref().map(|mr| mr.index);
        for i in run {
            if Some(i) == menu_index {
                self.toggle_menu(now);
            } else if self.menu.as_ref().is_some_and(|mr| mr.menu.is_open()) {
                // A press queued before the menu opened.
            } else if !self.retries.iter().any(|&(r, _)| r == i) {
                self.run(i, now, now);
            }
        }
        self.start_prompt(now);
        self.drive_menu(now);
        let spec = crate::textures::image_spec(&self.state.borrow());
        self.images.render(spec);
        let report = self.state.borrow_mut().profiler.due(now);
        if report {
            Game::new(&self.state, now).log_profile();
        }
    }

    /// Runs the event handlers: events from mods, then game events, then entity changes.
    fn deliver(&mut self, now: u64) {
        let profiling = self.profiling();
        let game = Game::new(&self.state, now);
        let Runtime { handlers, watcher, .. } = self;
        if !handlers.on.is_empty() {
            let (mut raw, lost) = {
                let mut s = game.state.borrow_mut();
                let local = core::mem::take(&mut s.events.local);
                let mut seen = s.events.seen;
                let (raw, lost) = match &s.events.bus {
                    Some(b) => b.read(&mut seen),
                    None => (Vec::new(), 0),
                };
                s.events.seen = seen;
                let mut all = local;
                all.extend(raw);
                (all, lost)
            };
            if lost > 0 {
                crate::log!("events: {lost} event(s) from other mods were overwritten before this mod read them");
            }
            for r in raw.drain(..) {
                let Some(args) = Args::decode(&r.payload) else { continue };
                let ev = ModEvent { name: r.name, sender: r.sender, args };
                for (name, f) in handlers.on.iter_mut().filter(|(n, _)| n == "*" || *n == ev.name) {
                    let from = profiling.then(crate::profile::now_us);
                    if let Err(e) = f(&game, &ev) {
                        crate::log!("event `{}` handler failed: {e}", ev.name);
                    }
                    if let Some(t) = from {
                        let label = alloc::format!("event:{name}");
                        game.state.borrow_mut().profiler.add(&label, crate::profile::now_us().saturating_sub(t));
                    }
                }
            }
        } else {
            // Nobody listens: just keep up with the bus.
            let mut s = game.state.borrow_mut();
            s.events.local.clear();
            if let Some(next) = s.events.bus.as_ref().map(|b| b.next_seq()) {
                s.events.seen = next;
            }
        }
        let (game_paused, entities_paused) = {
            let s = game.state.borrow();
            (s.events.game_paused, s.events.entities_paused)
        };
        if game_paused {
            watcher.reset_player();
        }
        if entities_paused {
            watcher.reset_entities();
        }
        if !handlers.game.is_empty() && !game_paused {
            let mut events: Vec<GameEvent<'_>> = Vec::new();
            watcher.poll(&game, now, &mut events);
            for ev in &events {
                for f in handlers.game.iter_mut() {
                    let from = profiling.then(crate::profile::now_us);
                    if let Err(e) = f(&game, ev) {
                        crate::log!("game event `{}` handler failed: {e}", ev.name());
                    }
                    if let Some(t) = from {
                        let label = alloc::format!("event:{}", ev.name());
                        game.state.borrow_mut().profiler.add(&label, crate::profile::now_us().saturating_sub(t));
                    }
                }
            }
        }
        if (!handlers.created.is_empty() || !handlers.removed.is_empty()) && !entities_paused {
            let mut kinds: Vec<crate::EntityKind> = handlers.created.iter().map(|(k, _)| *k).chain(handlers.removed.iter().map(|(k, _)| *k)).collect();
            kinds.dedup();
            kinds.sort_by_key(|k| *k as u8);
            kinds.dedup();
            let (created, removed) = watcher.scan(&game, now, &kinds);
            for e in &created {
                for (_, f) in handlers.created.iter_mut().filter(|(k, _)| *k == e.kind()) {
                    if let Err(err) = f(&game, e) {
                        crate::log!("entity created handler failed: {err}");
                    }
                }
            }
            for r in &removed {
                for (_, f) in handlers.removed.iter_mut().filter(|(k, _)| *k == r.kind) {
                    if let Err(err) = f(&game, r) {
                        crate::log!("entity removed handler failed: {err}");
                    }
                }
            }
        }
    }

    fn profiling(&self) -> bool {
        self.state.borrow().profiler.actions
    }

    fn toggle_menu(&mut self, now: u64) {
        let Some(mr) = &mut self.menu else { return };
        if mr.menu.is_open() {
            mr.menu.close();
            return;
        }
        crate::log!("menu: opening");
        let game = Game::new(&self.state, now);
        if mr.failed {
            // The menu can't be drawn: don't let an invisible menu take the keyboard.
            crate::log!("menu: not opened, it can't be shown (see the earlier `menu:` line)");
            let _ = game.notify("VITrainer: the menu can't be shown in this game build");
            return;
        }
        match mr.handler.open(&game) {
            Ok(page) => {
                mr.menu.open(page);
                mr.vertical = VerticalNavigation::default();
                mr.presses.sync(&MenuKeyboard(&keys::read_keyboard()));
                mr.queued.clear();
            }
            Err(e) => crate::log!("menu: can't open: {e}"),
        }
    }

    /// Shows a text prompt a mod asked for ([`Game::ask_text`]).
    fn start_prompt(&mut self, now: u64) {
        let Some(req) = self.state.borrow_mut().prompt_request.take() else { return };
        let mr = self.menu.get_or_insert_with(|| MenuRuntime::new(usize::MAX, Box::new(NoMenu)));
        let game = Game::new(&self.state, now);
        if mr.failed || mr.menu.is_open() {
            let why = if mr.failed { "the menu can't be shown" } else { "the mod's menu is open" };
            crate::log!("text prompt `{}`: not shown, {why}", req.title);
            if let Err(e) = (req.done)(&game, None) {
                crate::log!("text prompt: the answer's handler failed: {e}");
            }
            let pages = core::mem::take(&mut mr.resume);
            if !mr.failed && !mr.menu.is_open() {
                mr.menu.restore(pages);
            }
            return;
        }
        let (p, page) = crate::prompt::Prompt::open(req);
        mr.menu.open(page);
        mr.vertical = VerticalNavigation::default();
        mr.presses.sync(&MenuKeyboard(&keys::read_keyboard()));
        mr.queued.clear();
        mr.prompt = Some(p);
        self.state.borrow_mut().prompt_open = true;
    }

    /// Applies the menu's queued key presses and shows the result.
    fn drive_menu(&mut self, now: u64) {
        let Some(mr) = &mut self.menu else { return };
        let MenuRuntime { handler, menu, queued, prompt, resume, .. } = mr;
        let mut answer: Option<Option<String>> = None;
        if core::mem::take(&mut self.state.borrow_mut().prompt_cancel) && prompt.is_some() {
            menu.close();
            answer = Some(None);
        }
        for (key, shift) in core::mem::take(queued) {
            let Some(input) = Input::from_key(key, shift) else { continue };
            match (menu.input(input), prompt.as_mut()) {
                (Some(event), Some(p)) => {
                    if let Some(a) = p.event(menu, event) {
                        answer = Some(a);
                    }
                }
                (None | Some(Event::Closed), None) => {}
                (Some(event), None) => {
                    let game = Game::new(&self.state, now);
                    if let Err(e) = handler.event(&game, menu, event) {
                        crate::log!("menu: {e}");
                    }
                    // The mod closed the menu to ask for text: keep its pages to come back to.
                    if !menu.is_open() && self.state.borrow().prompt_request.is_some() {
                        *resume = menu.take_parked();
                    }
                }
                (None, Some(_)) => {}
            }
            if !menu.is_open() {
                break;
            }
        }
        if let Some(mut p) = prompt.take() {
            if answer.is_none() && menu.is_open() {
                *prompt = Some(p);
            } else {
                // Answered, or closed some other way (the menu key): cancelled.
                self.state.borrow_mut().prompt_open = false;
                let game = Game::new(&self.state, now);
                let back = answer.is_some();
                p.finish(&game, answer.flatten());
                // Answered or backed out of: back to the mod's page it was asked from. Closed with
                // the menu key: the menu stays closed.
                let mut pages = core::mem::take(resume);
                // Something renamed by the answer shows its new name at once.
                for (old, new) in core::mem::take(&mut self.state.borrow_mut().relabels) {
                    for page in pages.iter_mut() {
                        page.relabel(&old, &new);
                    }
                    menu.relabel(&old, &new);
                }
                if back && !menu.is_open() && self.state.borrow().prompt_request.is_none() {
                    menu.restore(pages);
                }
            }
        }
        if prompt.is_none() && menu.is_open() {
            handler.refresh(&Game::new(&self.state, now), menu);
        }
        let style = {
            let state = self.state.borrow();
            let mut style = state.menu_style.clone();
            if let Some([backdrop, logo]) = &state.menu_header_images {
                use core::fmt::Write;
                let _ = write!(style,
                    "\nheader_submenu={}\nheader_backdrop_image={backdrop}\nheader_logo_image={logo}",
                    u8::from(mr.menu.is_submenu()));
            }
            style
        };
        mr.render(&style);
    }

    /// Runs action `i`, first attempted at `since`.
    fn run(&mut self, i: usize, since: u64, now: u64) {
        let game = Game::new(&self.state, now);
        let a = &mut self.m.actions[i];
        let from = game.state.borrow().profiler.actions.then(crate::profile::now_us);
        let result = (a.run)(&game);
        if let Some(t) = from {
            let us = crate::profile::now_us().saturating_sub(t);
            game.state.borrow_mut().profiler.add(&alloc::format!("action:{}", a.name), us);
        }
        match result {
            Ok(()) => {
                if since != now {
                    crate::log!("action `{}` done after waiting {} ms", a.name, now - since);
                }
            }
            Err(Error::ModelStreaming) if now.saturating_sub(since) < self.settings.model_wait_ms => {
                if since == now {
                    crate::log!("action `{}`: waiting for a model to stream in", a.name);
                }
                self.retries.push((i, since));
            }
            Err(Error::ModelStreaming) => crate::log!("action `{}` failed: {}", a.name, Error::ModelNotLoaded),
            Err(e) => crate::log!("action `{}` failed: {e}", a.name),
        }
    }
}

/// The images a mod shows ([`Game::show_image`]): their own instance of the menu movie (its image
/// layer), created the first time an image is shown.
#[derive(Default)]
struct ImageRuntime {
    movie: Option<ui::Movie>,
    failed: bool,
    /// The image set the movie shows now.
    shown: String,
}

impl ImageRuntime {
    fn render(&mut self, spec: String) {
        if spec == self.shown || self.failed {
            return;
        }
        if self.movie.is_none() {
            let (slot, _) = link::slot();
            let name = alloc::format!("zrox_images_{slot}");
            // SAFETY: on the home thread, inside the hook. A scene id apart from the menus' ones.
            match unsafe { ui::Movie::create(MENU_MOVIE, &name, slot.wrapping_add(0x100)) } {
                Ok(m) => self.movie = Some(m),
                Err(e) => {
                    crate::log!("images: can't be shown: {e}");
                    self.failed = true;
                    return;
                }
            }
        }
        let Some(movie) = &mut self.movie else { return };
        if !movie.on_screen() {
            if !movie.ready() {
                return;
            }
            if let Err(e) = movie.show() {
                crate::log!("images: can't be shown: {e}");
                self.failed = true;
                return;
            }
        }
        match movie.invoke("root.zrox_images", &[ui::Arg::Str(&spec)]) {
            None => {}
            Some(ok) => {
                if !ok {
                    crate::log!("images: the movie didn't take the update");
                }
                self.shown = spec;
            }
        }
    }
}

/// A mod's menu while the game runs.
struct MenuRuntime {
    /// The index of the action that opens and closes it.
    index: usize,
    handler: Box<dyn MenuHandler>,
    menu: Menu,
    presses: KeyPresses,
    vertical: VerticalNavigation,
    /// Presses seen while open, `(key, shift held)`, applied on the home thread.
    queued: Vec<(Key, bool)>,
    movie: Option<ui::Movie>,
    /// A text prompt on screen ([`Game::ask_text`]); it has the menu while it is open.
    prompt: Option<crate::prompt::Prompt>,
    /// The mod's pages a prompt took the menu from: they come back when the prompt is answered or
    /// cancelled, so the player stays where they were.
    resume: Vec<crate::menu::Page>,
    /// The movie couldn't be created; the menu works but isn't shown.
    failed: bool,
    /// What the movie shows now (`None`: hidden).
    shown: Option<View>,
    shown_notice: Option<String>,
    backspace_owned: bool,
    /// The style the movie has (`None`: its defaults).
    style_shown: Option<String>,
    viewport_shown: Option<(u32, u32)>,
    /// The movie refused `zrox_set` with the style riding along: send it on its own instead.
    style_apart: bool,
    /// The controller's menu buttons.
    pad: PadMenu,
}

const PAD_UP: u8 = 1;
const PAD_DOWN: u8 = 2;
const PAD_LEFT: u8 = 4;
const PAD_A: u8 = 8;
const PAD_B: u8 = 16;
const PAD_LB: u8 = 32;
const PAD_RB: u8 = 64;
const PAD_RIGHT: u8 = 128;

struct MenuKeyboard<'a>(&'a dyn KeyState);

impl KeyState for MenuKeyboard<'_> {
    fn is_down(&self, key: Key) -> bool {
        match key {
            Key::Up => self.0.is_down(Key::Up) || self.0.is_down(Key::Numpad8),
            Key::Down => self.0.is_down(Key::Down) || self.0.is_down(Key::Numpad2),
            Key::Numpad8 | Key::Numpad2 => false,
            _ => self.0.is_down(key),
        }
    }
}

const VERTICAL_KEYS: [(Key, u8); 2] = [(Key::Up, PAD_UP), (Key::Down, PAD_DOWN)];

/// A runtime can relay a keyboard direction through controller input too, a poll later.
/// Suppress overlapping reports by direction while preserving separate taps from one source.
#[derive(Default)]
struct VerticalNavigation {
    keyboard_held_at: [Option<u64>; 2],
    pad_pressed_at: [Option<u64>; 2],
}

impl VerticalNavigation {
    const ALIAS_WINDOW_MS: u64 = 120;

    fn recent(at: Option<u64>, now: u64) -> bool {
        at.is_some_and(|at| now.saturating_sub(at) < Self::ALIAS_WINDOW_MS)
    }

    fn filter_pad(&mut self, keyboard: &impl KeyState, mut pad: u8, now: u64) -> u8 {
        for (i, (key, mask)) in VERTICAL_KEYS.into_iter().enumerate() {
            if keyboard.is_down(key) {
                self.keyboard_held_at[i] = Some(now);
            }
            if Self::recent(self.keyboard_held_at[i], now) {
                pad &= !mask;
            }
        }
        pad
    }

    fn note_pad(&mut self, key: Key, now: u64) {
        if let Some(i) = VERTICAL_KEYS.iter().position(|&(direction, _)| direction == key) {
            self.pad_pressed_at[i] = Some(now);
        }
    }

    fn accept_keyboard(&self, key: Key, now: u64) -> bool {
        VERTICAL_KEYS.iter().position(|&(direction, _)| direction == key)
            .is_none_or(|i| !Self::recent(self.pad_pressed_at[i], now))
    }
}

use crate::controls::Control;

/// The controller buttons the menu reads, each by any of the controls the game names it with.
const PAD_CONTROLS: [(u8, [Control; 2]); 8] = [
    (PAD_UP, [Control::named("INPUT_FRONTEND_UP"), Control::named("INPUT_SCRIPT_PAD_UP")]),
    (PAD_DOWN, [Control::named("INPUT_FRONTEND_DOWN"), Control::named("INPUT_SCRIPT_PAD_DOWN")]),
    (PAD_LEFT, [Control::named("INPUT_FRONTEND_LEFT"), Control::named("INPUT_SCRIPT_PAD_LEFT")]),
    (PAD_RIGHT, [Control::named("INPUT_FRONTEND_RIGHT"), Control::named("INPUT_SCRIPT_PAD_RIGHT")]),
    (PAD_A, [Control::named("INPUT_FRONTEND_ACCEPT"), Control::named("INPUT_SCRIPT_RDOWN")]),
    (PAD_B, [Control::named("INPUT_FRONTEND_CANCEL"), Control::named("INPUT_SCRIPT_RRIGHT")]),
    (PAD_LB, [Control::named("INPUT_FRONTEND_LB"), Control::named("INPUT_SCRIPT_LB")]),
    (PAD_RB, [Control::named("INPUT_FRONTEND_RB"), Control::named("INPUT_SCRIPT_RB")]),
];

/// Kept from the game while the menu is open: the D-pad,
/// A, B and the shoulder buttons. Sticks and triggers stay with the game.
const PAD_BLOCKED: [Control; 16] = [
    Control::named("INPUT_FRONTEND_UP"),
    Control::named("INPUT_FRONTEND_DOWN"),
    Control::named("INPUT_FRONTEND_LEFT"),
    Control::named("INPUT_FRONTEND_RIGHT"),
    Control::named("INPUT_FRONTEND_ACCEPT"),
    Control::named("INPUT_FRONTEND_CANCEL"),
    Control::named("INPUT_FRONTEND_LB"),
    Control::named("INPUT_FRONTEND_RB"),
    Control::named("INPUT_SCRIPT_PAD_UP"),
    Control::named("INPUT_SCRIPT_PAD_DOWN"),
    Control::named("INPUT_SCRIPT_PAD_LEFT"),
    Control::named("INPUT_SCRIPT_PAD_RIGHT"),
    Control::named("INPUT_SCRIPT_RDOWN"),
    Control::named("INPUT_SCRIPT_RRIGHT"),
    Control::named("INPUT_PHONE"),
    Control::named("INPUT_JUMP"),
];

/// Actions on X, View, Menu and stick clicks, which the host's menu mask does not cover.
const HOST_PAD_BLOCKED: [Control; 19] = [
    Control::named("INPUT_JUMP"),
    Control::named("INPUT_PARACHUTE_DEPLOY"),
    Control::named("INPUT_VEH_HANDBRAKE"),
    Control::named("INPUT_FRONTEND_X"),
    Control::named("INPUT_SCRIPT_RLEFT"),
    Control::named("INPUT_NEXT_CAMERA"),
    Control::named("INPUT_FRONTEND_SELECT"),
    Control::named("INPUT_SCRIPT_SELECT"),
    Control::named("INPUT_FRONTEND_PAUSE"),
    Control::named("INPUT_FRONTEND_PAUSE_ALTERNATE"),
    Control::named("INPUT_MAP"),
    Control::named("INPUT_DUCK"),
    Control::named("INPUT_VEH_DUCK"),
    Control::named("INPUT_VEH_HORN"),
    Control::named("INPUT_LOOK_BEHIND"),
    Control::named("INPUT_FRONTEND_LS"),
    Control::named("INPUT_FRONTEND_RS"),
    Control::named("INPUT_SCRIPT_LS"),
    Control::named("INPUT_SCRIPT_RS"),
];

/// The game's own actions on the menu's buttons (D-pad, A, B, LB, RB), kept from the game while
/// the menu is open without host masking. Names the game doesn't have are ignored.
const GAME_ACTIONS_BLOCKED: [Control; 30] = [
    // A
    Control::named("INPUT_SPRINT"),
    Control::named("INPUT_VEH_HANDBRAKE"),
    Control::named("INPUT_DIVE"),
    // B
    Control::named("INPUT_MELEE_ATTACK_LIGHT"),
    Control::named("INPUT_MELEE_ATTACK_HEAVY"),
    Control::named("INPUT_MELEE_ATTACK_ALTERNATE"),
    Control::named("INPUT_RELOAD"),
    Control::named("INPUT_VEH_CIN_CAM"),
    Control::named("INPUT_CONTEXT_SECONDARY"),
    Control::named("INPUT_DUCK"),
    // LB
    Control::named("INPUT_SELECT_WEAPON"),
    Control::named("INPUT_VEH_SELECT_NEXT_WEAPON"),
    Control::named("INPUT_VEH_RADIO_WHEEL"),
    Control::named("INPUT_VEH_SHUFFLE"),
    Control::named("INPUT_VEH_DUCK"),
    // RB
    Control::named("INPUT_COVER"),
    Control::named("INPUT_MELEE_BLOCK"),
    Control::named("INPUT_VEH_LOOK_BEHIND"),
    Control::named("INPUT_VEH_DROP_PROJECTILE"),
    // D-pad
    Control::named("INPUT_PHONE"),
    Control::named("INPUT_CHARACTER_WHEEL"),
    Control::named("INPUT_HUD_SPECIAL"),
    Control::named("INPUT_DETONATE"),
    Control::named("INPUT_CONTEXT"),
    Control::named("INPUT_INTERACTION_MENU"),
    Control::named("INPUT_MULTIPLAYER_INFO"),
    Control::named("INPUT_VEH_HEADLIGHT"),
    Control::named("INPUT_VEH_NEXT_RADIO"),
    Control::named("INPUT_VEH_PREV_RADIO"),
    Control::named("INPUT_SPECIAL_ABILITY"),
];

/// The keys that drive the menu (and F4, which opens it): pressing one means the menu is being
/// used from the keyboard.
const MENU_KEYS: [Key; 10] = [Key::Up, Key::Down, Key::Left, Key::Right, Key::Enter, Key::Backspace, Key::Escape, Key::PageUp, Key::PageDown, Key::F4];

/// Kept from the game while the menu is used from the keyboard: the game's actions on the menu's
/// keys (the arrows, Enter, Backspace and Esc: its own menus, pause, the phone).
const BACKSPACE_GAME_ACTIONS: [Control; 5] = [
    Control::named("INPUT_FRONTEND_CANCEL"),
    Control::named("INPUT_CELLPHONE_CANCEL"),
    Control::named("INPUT_CURSOR_CANCEL"),
    Control::named("INPUT_SCRIPT_RRIGHT"),
    Control::named("INPUT_REPLAY_CANCEL"),
];

const KEYBOARD_BLOCKED: [Control; 15] = [
    Control::named("INPUT_FRONTEND_UP"),
    Control::named("INPUT_FRONTEND_DOWN"),
    Control::named("INPUT_FRONTEND_LEFT"),
    Control::named("INPUT_FRONTEND_RIGHT"),
    Control::named("INPUT_FRONTEND_ACCEPT"),
    Control::named("INPUT_FRONTEND_CANCEL"),
    Control::named("INPUT_FRONTEND_SELECT"),
    Control::named("INPUT_FRONTEND_PAUSE"),
    Control::named("INPUT_FRONTEND_PAUSE_ALTERNATE"),
    Control::named("INPUT_CELLPHONE_CANCEL"),
    Control::named("INPUT_PHONE"),
    Control::named("INPUT_SCRIPT_PAD_UP"),
    Control::named("INPUT_SCRIPT_PAD_DOWN"),
    Control::named("INPUT_SCRIPT_PAD_LEFT"),
    Control::named("INPUT_SCRIPT_PAD_RIGHT"),
];

/// Game actions for RT, LT and Y, including the front-end and script aliases.
const PAD_PASSTHROUGH: [Control; 18] = [
    Control::named("INPUT_ENTER"),
    Control::named("INPUT_VEH_EXIT"),
    Control::named("INPUT_ATTACK"),
    Control::named("INPUT_AIM"),
    Control::named("INPUT_VEH_ACCELERATE"),
    Control::named("INPUT_VEH_BRAKE"),
    Control::named("INPUT_VEH_BOAT_ACCELERATE"),
    Control::named("INPUT_VEH_BOAT_BRAKE"),
    Control::named("INPUT_VEH_FLY_THROTTLE_UP"),
    Control::named("INPUT_VEH_FLY_THROTTLE_DOWN"),
    Control::named("INPUT_VEH_PUSHBIKE_REAR_BRAKE"),
    Control::named("INPUT_VEH_PUSHBIKE_FRONT_BRAKE"),
    Control::named("INPUT_FRONTEND_RT"),
    Control::named("INPUT_FRONTEND_LT"),
    Control::named("INPUT_FRONTEND_Y"),
    Control::named("INPUT_SCRIPT_RT"),
    Control::named("INPUT_SCRIPT_LT"),
    Control::named("INPUT_SCRIPT_RUP"),
];

/// Movement, steering and camera controls remain available while the menu is open.
const STICKS: [Control; 18] = [
    Control::named("INPUT_MOVE_LR"),
    Control::named("INPUT_MOVE_UD"),
    Control::named("INPUT_MOVE_LEFT_ONLY"),
    Control::named("INPUT_MOVE_RIGHT_ONLY"),
    Control::named("INPUT_MOVE_UP_ONLY"),
    Control::named("INPUT_MOVE_DOWN_ONLY"),
    Control::named("INPUT_LOOK_LR"),
    Control::named("INPUT_LOOK_UD"),
    Control::named("INPUT_LOOK_LEFT_ONLY"),
    Control::named("INPUT_LOOK_RIGHT_ONLY"),
    Control::named("INPUT_LOOK_UP_ONLY"),
    Control::named("INPUT_LOOK_DOWN_ONLY"),
    Control::named("INPUT_VEH_MOVE_LR"),
    Control::named("INPUT_VEH_MOVE_UD"),
    Control::named("INPUT_VEH_MOVE_LEFT_ONLY"),
    Control::named("INPUT_VEH_MOVE_RIGHT_ONLY"),
    Control::named("INPUT_VEH_MOVE_UP_ONLY"),
    Control::named("INPUT_VEH_MOVE_DOWN_ONLY"),
];

fn block_game_control(control: Control, reading_game: bool) -> bool {
    !(STICKS.contains(&control)
        || PAD_PASSTHROUGH.contains(&control)
        || (reading_game && PAD_CONTROLS.iter().any(|(_, controls)| controls.contains(&control))))
}

/// Every control action the game has (its own table of their names).
fn all_controls() -> impl Iterator<Item = Control> {
    use zrox_rt::layout::game::{CONTROL_NAMES, CONTROL_NAME_COUNT};
    let base = zrox_rt::link::game_addr(CONTROL_NAMES.rva) as *const u32;
    // SAFETY: CONTROL_NAMES is checked against the game at load; the table is read-only data.
    (0..CONTROL_NAME_COUNT).map(move |i| Control::from_hash(unsafe { core::ptr::read_unaligned(base.add(i)) }))
}

/// The menu buttons held now. A button whose keyboard stand-in key is down is left out: with no
/// controller connected the keyboard is a pad too, and the menu already reads those keys.
fn pad_buttons(table: &impl KeyState) -> u8 {
    let mut held = 0;
    for (bit, controls) in PAD_CONTROLS {
        if controls.iter().any(|&c| crate::controls::held_raw(c)) {
            held |= bit;
        }
    }
    held & !keyboard_pad_aliases(table)
}

fn keyboard_pad_aliases(table: &impl KeyState) -> u8 {
    [
        (PAD_UP, table.is_down(Key::Up)),
        (PAD_DOWN, table.is_down(Key::Down)),
        (PAD_LEFT, table.is_down(Key::Left)),
        (PAD_RIGHT, table.is_down(Key::Right)),
        (PAD_A, table.is_down(Key::Enter)),
        (PAD_B, table.is_down(Key::Backspace) || table.is_down(Key::Escape)),
    ].into_iter().fold(0, |mask, (bit, down)| if down { mask | bit } else { mask })
}

/// The page VIctory shares for the menu (Z-ROX builds of CGBJ): the host pads' buttons, read
/// before the game gets them, and a flag that makes the host hold the menu's buttons back from
/// the game while the menu is open.
mod pad_share {
    use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

    const ADDRESS: usize = 0x5A52_4F58_0000;
    const MAGIC: u32 = 0x5A52_4F58;
    const VERSION: usize = 4;
    const BUTTONS: usize = 8;
    const MENU_OPEN: usize = 12;
    const HEARTBEAT: usize = 16;
    /// 0: not looked for yet, 1: present, else the time (ms, +2) of the last look that missed.
    static STATE: AtomicUsize = AtomicUsize::new(0);

    fn word(page: usize, offset: usize) -> &'static AtomicU32 {
        // SAFETY: `page` is the committed, read-write page checked in `page`, which the host
        // keeps for the life of the process.
        unsafe { &*((page + offset) as *const AtomicU32) }
    }

    fn shared_page() -> bool {
        zrox_rt::sys::query(ADDRESS).is_some_and(|r| r.writable() && r.base == ADDRESS && r.size >= 20)
            && word(ADDRESS, 0).load(Ordering::Acquire) == MAGIC
            && word(ADDRESS, VERSION).load(Ordering::Relaxed) == 1
    }

    /// The supplied DILIH build initializes its controller-share pointer on the first poll.
    /// Attaching after a stock launch can leave the completed cache empty. Publish the same v1
    /// page the host creates for LARP_TRAINER=1, with the same process lifetime.
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    fn attach_dilih_page() -> bool {
        use zrox_rt::{sys, win32};

        let Some(image) = (unsafe { win32::find_module("larp.exe") }) else { return false };
        let base = image as usize;
        let matches = |offset: usize, expected: &[u8]| {
            let address = base + offset;
            sys::query(address).is_some_and(|r| {
                r.readable() && address + expected.len() <= r.base.saturating_add(r.size)
            }) && unsafe { core::slice::from_raw_parts(address as *const u8, expected.len()) } == expected
        };
        // DILIH ae3a8f28: the exchange checks the completed state and loads the cached page.
        // The initializer embeds the fixed page address and explicitly writes the v1 header.
        if !matches(0x6f_7673, &[0x8b, 0x05, 0xb7, 0x67, 0xa8, 0x00, 0x85, 0xc0, 0x0f, 0x85,
            0x3f, 0x01, 0x00, 0x00, 0x48, 0x8b, 0x15, 0xa0, 0x67, 0xa8, 0x00, 0x31, 0xc0, 0x48,
            0x85, 0xd2])
            || !matches(0x6f_b8ea, &[0x48, 0xb9, 0x04, 0x00, 0x58, 0x4f, 0x52, 0x5a, 0x00, 0x00,
                0xc7, 0x01, 0x01, 0x00, 0x00, 0x00, 0xc7, 0x06, 0x58, 0x4f, 0x52, 0x5a])
        {
            return false;
        }
        let cache = base + 0x117_de28;
        if !sys::query(cache).is_some_and(|r| r.writable() && cache + 12 <= r.base.saturating_add(r.size)) {
            return false;
        }
        let state = word(cache, 8);
        let page = unsafe { &*(cache as *const AtomicUsize) };
        if state.load(Ordering::Acquire) != 0 || page.load(Ordering::Acquire) != 0 {
            return false;
        }
        let Some(api) = win32::api() else { return false };
        let address = unsafe {
            (api.virtual_alloc)(ADDRESS as *const _, 4096, win32::MEM_COMMIT | win32::MEM_RESERVE, win32::PAGE_READWRITE)
        } as usize;
        if address != ADDRESS {
            return false;
        }
        word(ADDRESS, VERSION).store(1, Ordering::Relaxed);
        word(ADDRESS, 0).store(MAGIC, Ordering::Release);
        if page.compare_exchange(0, ADDRESS, Ordering::Release, Ordering::Relaxed).is_err() {
            return false;
        }
        crate::log!("pad: activated DILIH controller sharing after attachment");
        true
    }

    #[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
    fn attach_dilih_page() -> bool {
        false
    }

    /// The pad-share code of a larp build (larp-amd 4.6.1 and other builds with the same trainer
    /// page): `mov eax, [rip+state]; test eax, eax; jnz ..; mov rdx, [rip+page]; xor eax, eax;
    /// test rdx, rdx; jz ..; mov [rdx+8], ecx; mov ecx, [rdx+0Ch]; cmp ecx, 1`. `None` (`0`) is a
    /// wildcard byte.
    const LARP_SHARE_CODE: [Option<u8>; 41] = {
        const W: Option<u8> = None;
        const fn b(x: u8) -> Option<u8> { Some(x) }
        [b(0x8b), b(0x05), W, W, W, W, b(0x85), b(0xc0), b(0x0f), b(0x85), W, W, W, W,
         b(0x48), b(0x8b), b(0x15), W, W, W, W, b(0x31), b(0xc0), b(0x48), b(0x85), b(0xd2),
         b(0x0f), b(0x84), W, W, W, W, b(0x89), b(0x4a), b(0x08), b(0x8b), b(0x4a), b(0x0c),
         b(0x83), b(0xf9), b(0x01)]
    };
    /// Its initializer writes the same v1 header this side expects: `mov rcx, page+4; mov dword
    /// [rcx], 1; mov dword [rsi], magic`.
    const LARP_SHARE_INIT: [u8; 22] = [0x48, 0xb9, 0x04, 0x00, 0x58, 0x4f, 0x52, 0x5a, 0x00, 0x00,
        0xc7, 0x01, 0x01, 0x00, 0x00, 0x00, 0xc7, 0x06, 0x58, 0x4f, 0x52, 0x5a];

    /// Finds, once, where a larp build keeps its controller-share page (the slot its pad code
    /// reads; the "done" word 8 bytes after it). 0: not looked yet, 1: none.
    static LARP_SLOT: AtomicUsize = AtomicUsize::new(0);

    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    unsafe fn find_larp_slot() -> Option<usize> {
        use zrox_rt::{sys, win32};
        let base = win32::find_module("larp.exe")? as usize;
        let rd16 = |a: usize| core::ptr::read_unaligned(a as *const u16) as usize;
        let rd32 = |a: usize| core::ptr::read_unaligned(a as *const u32) as usize;
        let readable = |a: usize, n: usize| sys::query(a).is_some_and(|r| r.readable() && a + n <= r.base.saturating_add(r.size));
        if !readable(base, 0x400) || rd16(base) != 0x5a4d {
            return None;
        }
        let nt = base + rd32(base + 0x3c);
        if !readable(nt, 0x108) || rd32(nt) != 0x4550 {
            return None;
        }
        let sections = rd16(nt + 6);
        let table = nt + 0x18 + rd16(nt + 0x14);
        let (mut code, mut init) = (None, false);
        for s in 0..sections.min(32) {
            let header = table + 40 * s;
            if !readable(header, 40) || rd32(header + 36) & 0x2000_0000 == 0 {
                continue;
            }
            let (start, size) = (base + rd32(header + 12), rd32(header + 8));
            // Whole pages, one region at a time (the section is mapped read-execute).
            let mut at = start;
            while at < start + size {
                let Some(region) = sys::query(at) else { break };
                let end = region.base.saturating_add(region.size).min(start + size);
                if region.readable() && end > at {
                    let bytes = core::slice::from_raw_parts(at as *const u8, end - at);
                    if !init {
                        init = bytes.windows(LARP_SHARE_INIT.len()).any(|w| w == LARP_SHARE_INIT);
                    }
                    if code.is_none() {
                        code = bytes.windows(LARP_SHARE_CODE.len()).position(|w| {
                            w.iter().zip(LARP_SHARE_CODE.iter()).all(|(x, p)| p.is_none_or(|p| p == *x))
                        }).map(|i| at + i);
                    }
                }
                if end <= at {
                    break;
                }
                at = end;
            }
        }
        let code = code.filter(|_| init)?;
        let disp = |a: usize| core::ptr::read_unaligned(a as *const i32) as isize;
        let state = (code as isize + 6 + disp(code + 2)) as usize;
        let slot = (code as isize + 21 + disp(code + 17)) as usize;
        (state == slot + 8 && sys::query(slot).is_some_and(|r| r.writable() && slot + 12 <= r.base.saturating_add(r.size)))
            .then_some(slot)
    }

    /// A larp build started without `LARP_TRAINER=1` (by its own scripts, then VITrainer attached):
    /// once its pad code has looked for the page and found none, the same v1 page is made here and
    /// handed to it, so larp holds the menu's buttons back from the game and passes everything else
    /// (sticks, triggers) through, and every pad it reads (PlayStation ones too) drives the menu.
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    fn attach_larp_page() -> bool {
        use zrox_rt::win32;
        let mut slot = LARP_SLOT.load(Ordering::Relaxed);
        if slot == 0 {
            // SAFETY: only readable regions of larp.exe's own image are read.
            slot = unsafe { find_larp_slot() }.unwrap_or(1);
            LARP_SLOT.store(slot, Ordering::Relaxed);
            if slot != 1 {
                crate::log!("pad: found larp's controller-share slot at larp.exe+{:#x}",
                    slot - unsafe { win32::find_module("larp.exe") }.map_or(0, |b| b as usize));
            }
        }
        if slot == 1 {
            return false;
        }
        // SAFETY: the slot and its "done" word are in larp.exe's writable data (checked above).
        let done = word(slot, 8);
        let page = unsafe { &*(slot as *const AtomicUsize) };
        // Not looked for yet (the slot still holds larp's initializer): try again later.
        if done.load(Ordering::Acquire) != 0 || page.load(Ordering::Acquire) != 0 {
            return false;
        }
        let Some(api) = win32::api() else { return false };
        let address = unsafe {
            (api.virtual_alloc)(ADDRESS as *const _, 4096, win32::MEM_COMMIT | win32::MEM_RESERVE, win32::PAGE_READWRITE)
        } as usize;
        if address != ADDRESS {
            return false;
        }
        word(ADDRESS, VERSION).store(1, Ordering::Relaxed);
        word(ADDRESS, 0).store(MAGIC, Ordering::Release);
        if page.compare_exchange(0, ADDRESS, Ordering::Release, Ordering::Relaxed).is_err() {
            return false;
        }
        crate::log!("pad: activated larp's controller sharing after attachment");
        true
    }

    #[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
    fn attach_larp_page() -> bool {
        false
    }

    /// The active controller-share page, retried while the host is starting.
    pub fn page(now: u64) -> Option<usize> {
        match STATE.load(Ordering::Relaxed) {
            1 => return Some(ADDRESS),
            0 => {}
            missed if (now as usize) < missed - 2 + 1000 => return None,
            _ => {}
        }
        let found = shared_page() || attach_dilih_page() || attach_larp_page();
        if found {
            crate::log!("pad: the host shares the controller with the menu");
        }
        STATE.store(if found { 1 } else { now as usize + 2 }, Ordering::Relaxed);
        found.then_some(ADDRESS)
    }

    /// The menu buttons held on the host's pads (GameInput bits to the menu's).
    pub fn menu_buttons(page: usize) -> u8 {
        let b = word(page, BUTTONS).load(Ordering::Acquire);
        let map = [
            (0x40, super::PAD_UP),
            (0x80, super::PAD_DOWN),
            (0x100, super::PAD_LEFT),
            (0x200, super::PAD_RIGHT),
            (0x4, super::PAD_A),
            (0x8, super::PAD_B),
            (0x400, super::PAD_LB),
            (0x800, super::PAD_RB),
        ];
        map.iter().filter(|(bit, _)| b & bit != 0).fold(0, |all, (_, m)| all | m)
    }

    /// Tells the host whether the menu is open, with a heartbeat so a gone menu ends the hold.
    pub fn set_open(page: usize, open: bool) {
        word(page, MENU_OPEN).store(open as u32, Ordering::Release);
        word(page, HEARTBEAT).fetch_add(1, Ordering::AcqRel);
    }
}

/// The controller read straight from Windows (XInput), for when VIctory shares no page: the menu
/// buttons held on any connected pad, or `None` when XInput isn't loaded in the process or no pad
/// is connected through it (a missing XInput is looked for again every 5 s; nothing is loaded).
mod host_pad {
    use core::sync::atomic::{AtomicUsize, Ordering};

    type GetState = unsafe extern "system" fn(u32, *mut XInputState) -> u32;

    #[repr(C)]
    #[derive(Default)]
    struct XInputState {
        packet: u32,
        buttons: u16,
        left_trigger: u8,
        right_trigger: u8,
        thumbs: [i16; 4],
    }

    /// The `XInputGetState` address, or 0 when not found.
    static FUNC: AtomicUsize = AtomicUsize::new(0);
    /// 0: not looked for yet, else the time (ms, +1) of the last look that missed.
    static MISSED: AtomicUsize = AtomicUsize::new(0);

    fn func(now: u64) -> Option<GetState> {
        let f = FUNC.load(Ordering::Acquire);
        if f == 0 {
            let missed = MISSED.load(Ordering::Relaxed);
            if missed != 0 && (now as usize) < missed - 1 + 5000 {
                return None;
            }
            // SAFETY: only modules already loaded in this (Windows x64) process are looked at.
            let found = ["xinput1_4.dll", "xinput1_3.dll", "xinput9_1_0.dll"]
                .iter()
                .find_map(|m| unsafe { zrox_rt::win32::resolve_proc(m, "XInputGetState") });
            match found {
                Some(p) => {
                    crate::log!("pad: reading the controller through XInput");
                    FUNC.store(p as usize, Ordering::Release);
                }
                None => {
                    if missed == 0 {
                        crate::log!("pad: XInput isn't loaded; the menu reads the game's controls");
                    }
                    MISSED.store(now as usize + 1, Ordering::Relaxed);
                    return None;
                }
            }
        }
        // SAFETY: the address of `XInputGetState` in a loaded XInput DLL.
        Some(unsafe { core::mem::transmute::<usize, GetState>(FUNC.load(Ordering::Acquire)) })
    }

    pub fn menu_buttons(now: u64) -> Option<u8> {
        let get = func(now)?;
        let mut any = false;
        let mut buttons = 0u16;
        for user in 0..4 {
            let mut s = XInputState::default();
            // SAFETY: `s` is an XINPUT_STATE; 0 is ERROR_SUCCESS (a pad in that slot).
            if unsafe { get(user, &mut s) } == 0 {
                any = true;
                buttons |= s.buttons;
            }
        }
        if !any {
            return None;
        }
        let map = [
            (0x0001, super::PAD_UP),
            (0x0002, super::PAD_DOWN),
            (0x0004, super::PAD_LEFT),
            (0x0008, super::PAD_RIGHT),
            (0x1000, super::PAD_A),
            (0x2000, super::PAD_B),
            (0x0100, super::PAD_LB),
            (0x0200, super::PAD_RB),
        ];
        Some(map.iter().filter(|(bit, _)| buttons & bit != 0).fold(0, |all, (_, m)| all | m))
    }
}

const PAD_REPEAT_DELAY_MS: u64 = 270;
const PAD_REPEAT_INTERVAL_MS: u64 = 100;
const PAD_REPEAT_FAST_AFTER_MS: u64 = 900;
const PAD_REPEAT_FAST_INTERVAL_MS: u64 = 60;

#[derive(Default)]
struct PadDirectionRepeat {
    direction: Option<(u8, Key)>,
    started: u64,
    next: u64,
}

impl PadDirectionRepeat {
    fn poll(&mut self, directions: [(u8, Key); 2], held: u8, down: u8, now: u64, ready: bool) -> Option<Key> {
        if let Some(direction) = directions.into_iter().find(|&(bit, _)| (down & held) & bit != 0) {
            self.direction = Some(direction);
            self.started = now;
            self.next = now.saturating_add(PAD_REPEAT_DELAY_MS);
            return Some(direction.1);
        }
        let (bit, key) = self.direction?;
        if held & bit == 0 {
            self.direction = None;
            return None;
        }
        if !ready || now < self.next {
            return None;
        }
        let interval = if now.saturating_sub(self.started) >= PAD_REPEAT_FAST_AFTER_MS {
            PAD_REPEAT_FAST_INTERVAL_MS
        } else {
            PAD_REPEAT_INTERVAL_MS
        };
        // Start from this poll so a stalled frame doesn't cause a burst of repeats.
        self.next = now.saturating_add(interval);
        Some(key)
    }
}

/// Edges and repeats of the controller's menu buttons.
#[derive(Default)]
struct PadMenu {
    prev: u8,
    vertical: PadDirectionRepeat,
    horizontal: PadDirectionRepeat,
    /// Whether the blocking was logged since the menu opened.
    blocking: bool,
    /// Whether the menu is being driven from the keyboard (else the controller).
    keyboard: bool,
}

impl PadMenu {
    /// Whether RB + D-pad left was just pressed (open or close), and the menu keys the buttons
    /// mean while the menu is open. Stop generating repeats while a menu press is queued.
    fn poll(&mut self, held: u8, now: u64, menu: &Menu, repeats_ready: bool) -> (bool, Vec<Key>) {
        let down = held & !self.prev;
        self.prev = held;
        let toggle = held & PAD_RB != 0 && down & PAD_LEFT != 0;
        let mut keys = Vec::new();
        if !menu.is_open() || toggle {
            self.vertical = PadDirectionRepeat::default();
            self.horizontal = PadDirectionRepeat::default();
            return (toggle, keys);
        }
        if let Some(key) = self.vertical.poll([(PAD_UP, Key::Up), (PAD_DOWN, Key::Down)], held, down, now, repeats_ready) {
            keys.push(key);
        }
        let horizontal_held = if held & PAD_RB != 0 { held & !PAD_LEFT } else { held };
        if let Some(key) = self.horizontal.poll(
            [(PAD_RIGHT, Key::Right), (PAD_LEFT, Key::Left)],
            horizontal_held, down, now, repeats_ready && menu.can_repeat_horizontal(),
        ) {
            keys.push(key);
        }
        if down & PAD_A != 0 {
            keys.push(Key::Enter);
        }
        if down & PAD_B != 0 {
            keys.push(Key::Escape);
        }
        if down & PAD_LB != 0 {
            keys.push(Key::PageUp);
        }
        if down & PAD_RB != 0 && held & PAD_LEFT == 0 {
            keys.push(Key::PageDown);
        }
        (toggle, keys)
    }
}

/// The menu of a mod that registered none, made when it first asks for text.
struct NoMenu;

impl MenuHandler for NoMenu {
    fn open(&mut self, _: &Game<'_>) -> crate::Result<crate::menu::Page> {
        Err(Error::NotFound)
    }
    fn event(&mut self, _: &Game<'_>, _: &mut Menu, _: Event) -> crate::Result<()> {
        Ok(())
    }
}

impl MenuRuntime {
    fn new(index: usize, handler: Box<dyn MenuHandler>) -> Self {
        Self {
            index,
            handler,
            menu: Menu::new(),
            presses: KeyPresses::new(),
            vertical: VerticalNavigation::default(),
            queued: Vec::new(),
            movie: None,
            prompt: None,
            resume: Vec::new(),
            failed: false,
            shown: None,
            shown_notice: None,
            backspace_owned: false,
            style_shown: None,
            viewport_shown: None,
            style_apart: false,
            pad: PadMenu::default(),
        }
    }

    /// Brings the movie up to date with the menu.
    fn render(&mut self, style: &str) {
        let view = self.menu.view();
        let now = sys::now_ms();
        let notice = if view.is_some() {
            crate::menu::notice(now)
        } else {
            if let Some(text) = crate::menu::take_notice(now) {
                zrox_rt::engine::show_text(&text);
            }
            None
        };
        let restyle = !style.is_empty() && self.style_shown.as_deref() != Some(style);
        let viewport_changed = self.movie.as_ref().and_then(ui::Movie::extent) != self.viewport_shown;
        if self.failed || (view == self.shown && notice == self.shown_notice && !((restyle || viewport_changed) && view.is_some())) {
            return;
        }
        if view.is_some() && self.movie.is_none() {
            // SAFETY: on the home thread, inside the hook.
            // Each linked mod has its own scene and movie name.
            let (slot, count) = link::slot();
            let name = if count > 1 { alloc::format!("zrox_menu_{slot}") } else { "zrox_menu".into() };
            match unsafe { ui::Movie::create(MENU_MOVIE, &name, slot) } {
                Ok(m) => {
                    crate::log!("menu: movie loaded");
                    self.movie = Some(m);
                }
                Err(e) => {
                    crate::log!("menu: can't be shown: {e}");
                    self.failed = true;
                    // An invisible menu would still take the keyboard: close it.
                    self.menu.close();
                    return;
                }
            }
        }
        let Some(movie) = &mut self.movie else { return };
        let viewport = movie.extent();
        let restyle = restyle || viewport != self.viewport_shown;
        let movie_style = restyle.then(|| match viewport {
            Some((width, height)) => alloc::format!("{style}\nviewport_width={width}\nviewport_height={height}"),
            None => String::from(style),
        });
        if view.is_some() && !movie.on_screen() {
            if !movie.ready() {
                return; // the game runs the movie's first frame first: try again next call
            }
            match movie.show() {
                Ok(()) => crate::log!("menu: on screen"),
                Err(e) => {
                    crate::log!("menu: can't be shown: {e}");
                    self.failed = true;
                    self.menu.close();
                    return;
                }
            }
        }
        let done = match &view {
            Some(v) => {
                let counter = alloc::format!("{}/{}", v.position, v.count);
                let trainer_style = !v.verbatim_text && style.lines().any(|line| line == "name=VITrainer");
                let title = if trainer_style { title_case(&v.title) } else { v.title.clone() };
                let rows = encode_rows(&v.rows, trainer_style);
                let description = match notice.as_ref() {
                    Some(text) => {
                        let text = text.replace('\u{1}', " ");
                        if text.chars().count() > 35 {
                            text
                        } else {
                            alloc::format!("\u{1}{text}\u{1}{}", v.description)
                        }
                    }
                    None => v.description.clone(),
                };
                let highlighted = v.highlighted.map_or(-1, |h| h as i32);
                let search = v.search.as_deref().map_or(ui::Arg::Null, ui::Arg::Str);
                let six = [
                    ui::Arg::Str(&title),
                    search,
                    ui::Arg::Str(&counter),
                    ui::Arg::Str(&rows),
                    ui::Arg::Int(highlighted),
                    ui::Arg::Str(&description),
                ];
                let mut done = None;
                if let Some(spec) = movie_style.as_deref() {
                    // The look on its own first (the movie draws with it on the next view), so the
                    // log says whether the movie took it, whatever happens to the view's extra argument.
                    match movie.invoke("root.zrox_style", &[ui::Arg::Str(spec)]) {
                        Some(true) => crate::log!("menu: the movie applied the look"),
                        Some(false) => crate::log!("menu: the movie couldn't apply the look ({} bytes)", spec.len()),
                        None => {}
                    }
                }
                if !self.style_apart {
                    // The look rides along: the movie applies it when it changed.
                    let mut seven = six.to_vec();
                    seven.push(ui::Arg::Str(movie_style.as_deref().unwrap_or("")));
                    done = movie.invoke("root.zrox_set", &seven);
                    if done == Some(false) {
                        crate::log!("menu: the movie refused the view with the style; sending the style on its own from now on");
                        self.style_apart = true;
                    }
                }
                if self.style_apart {
                    done = movie.invoke("root.zrox_set", &six);
                }
                let preview = v.preview.as_ref();
                if preview != self.shown.as_ref().and_then(|shown| shown.preview.as_ref()) {
                    let spec = preview.map(|p| alloc::format!("{}\n{}\n{}", p.title, p.image, p.status)).unwrap_or_default();
                    let _ = movie.invoke("root.vitrainer_preview", &[ui::Arg::Str(&spec)]);
                }
                done
            }
            None => movie.invoke("root.zrox_hide", &[]),
        };
        match done {
            // Not ready yet (the game runs the movie's first frame first): try again next call.
            None => {}
            Some(ok) => {
                if !ok {
                    crate::log!("menu: the movie didn't take the update");
                } else {
                    if self.shown.is_none() && view.is_some() {
                        crate::log!("menu: shown");
                    }
                    if restyle && view.is_some() {
                        crate::log!("menu: style applied ({} bytes)", style.len());
                        self.style_shown = Some(style.into());
                        self.viewport_shown = viewport;
                    }
                }
                self.shown = view;
                self.shown_notice = notice;
            }
        }
    }
}

fn title_case(s: &str) -> String {
    let mut first = true;
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if first && ch.is_alphabetic() {
            out.extend(ch.to_uppercase());
            first = false;
        } else {
            out.push(ch);
            if ch.is_whitespace() || matches!(ch, '-' | '/' | '(') {
                first = true;
            }
        }
    }
    out
}

/// The rows as the movie takes them: kind, label, detail, horizontal control, optional slider.
fn encode_rows(rows: &[Row], trainer_style: bool) -> String {
    let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
    let mut out = String::new();
    for (i, r) in rows.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(match r.kind {
            RowKind::Action => "a",
            RowKind::Submenu => "s",
            RowKind::Toggle(false) => "0",
            RowKind::Toggle(true) => "1",
        });
        out.push('\t');
        let label = clean(&r.label);
        if trainer_style { out.push_str(&title_case(&label)); } else { out.push_str(&label); }
        out.push('\t');
        out.push_str(&clean(&r.detail));
        if r.horizontal_adjustment {
            out.push_str("\t1");
            if let Some(value) = r.slider {
                use core::fmt::Write;
                let _ = write!(out, "\t{value}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn row_details_and_horizontal_controls_are_encoded_independently() {
        let rows = [
            super::Row::submenu("Day Cycle Speed").detail("Normal"),
            super::Row::submenu("Time").detail("12:30").with_horizontal_adjustment(true),
            super::Row::action("Drunk").detail("35%").with_slider(35),
            super::Row::toggle("Always On", true),
        ];
        assert_eq!(
            super::encode_rows(&rows, true),
            "s\tDay Cycle Speed\tNormal\ns\tTime\t12:30\t1\na\tDrunk\t35%\t1\t35\n1\tAlways On\t"
        );
    }

    #[test]
    fn dpad_left_and_right_adjust_and_the_existing_chord_still_toggles() {
        let mut pad = PadMenu::default();
        let mut menu = Menu::new();
        menu.open(crate::menu::Page::new(1, "Test", vec![Row::action("Adjust").with_horizontal_adjustment(true)]));
        assert_eq!(pad.poll(PAD_RIGHT, 10, &menu, true), (false, vec![Key::Right]));
        assert!(pad.poll(0, 20, &menu, true).1.is_empty());
        assert_eq!(pad.poll(PAD_LEFT, 30, &menu, true), (false, vec![Key::Left]));
        pad.poll(0, 40, &menu, true);
        let (toggle, keys) = pad.poll(PAD_RB | PAD_LEFT, 50, &menu, true);
        assert!(toggle && keys.is_empty());
        assert_eq!(pad.poll(PAD_RB | PAD_LEFT, 1500, &menu, true), (false, vec![]));
    }

    #[test]
    fn all_four_pad_directions_repeat_and_accelerate_after_a_hold() {
        let mut menu = Menu::new();
        menu.open(crate::menu::Page::new(1, "Test", vec![Row::action("Adjust").with_slider(50)]));
        for (button, key) in [(PAD_UP, Key::Up), (PAD_DOWN, Key::Down), (PAD_LEFT, Key::Left), (PAD_RIGHT, Key::Right)] {
            let mut pad = PadMenu::default();
            assert_eq!(pad.poll(button, 0, &menu, true).1, vec![key]);
            assert!(pad.poll(button, PAD_REPEAT_DELAY_MS - 1, &menu, true).1.is_empty());
            assert_eq!(pad.poll(button, PAD_REPEAT_DELAY_MS, &menu, true).1, vec![key]);
            assert!(pad.poll(button, PAD_REPEAT_DELAY_MS + PAD_REPEAT_INTERVAL_MS - 1, &menu, true).1.is_empty());
            assert_eq!(pad.poll(button, PAD_REPEAT_FAST_AFTER_MS, &menu, true).1, vec![key]);
            assert_eq!(pad.poll(button, PAD_REPEAT_FAST_AFTER_MS + PAD_REPEAT_FAST_INTERVAL_MS, &menu, true).1, vec![key]);
            assert!(pad.poll(0, PAD_REPEAT_FAST_AFTER_MS + 100, &menu, true).1.is_empty());
        }
    }

    #[test]
    fn horizontal_hold_requires_a_control_and_pending_input_blocks_repeats() {
        let mut pad = PadMenu::default();
        let mut menu = Menu::new();
        menu.open(crate::menu::Page::new(1, "Test", vec![Row::action("Action")]));
        assert_eq!(pad.poll(PAD_RIGHT, 0, &menu, true).1, vec![Key::Right]);
        assert!(pad.poll(PAD_RIGHT, 500, &menu, true).1.is_empty());
        menu.push(crate::menu::Page::new(2, "Position", vec![Row::action("Save")]).with_directional_adjustment());
        assert!(pad.poll(PAD_RIGHT, 1000, &menu, false).1.is_empty());
        assert_eq!(pad.poll(PAD_RIGHT, 1500, &menu, true).1, vec![Key::Right]);
        assert!(pad.poll(PAD_RIGHT, 1501, &menu, true).1.is_empty());
        assert!(pad.poll(0, 1700, &menu, true).1.is_empty());
        assert_eq!(pad.poll(PAD_RIGHT, 1750, &menu, true).1, vec![Key::Right]);
        assert!(pad.poll(PAD_RIGHT, 1751, &menu, true).1.is_empty());
    }

    use super::*;

    #[test]
    fn vertical_keyboard_aliases_and_delayed_pad_reports_move_once() {
        struct Keys(&'static [Key]);
        impl KeyState for Keys {
            fn is_down(&self, key: Key) -> bool {
                self.0.contains(&key)
            }
        }
        let both_down = MenuKeyboard(&Keys(&[Key::Down, Key::Numpad2]));
        let released = MenuKeyboard(&Keys(&[]));
        let mut keys = KeyPresses::new();
        let mut vertical = VerticalNavigation::default();
        assert_eq!(keys.poll(&both_down, 10), vec![Key::Down]);
        assert_eq!(vertical.filter_pad(&both_down, 0, 10), 0);
        assert_eq!(vertical.filter_pad(&released, PAD_DOWN | PAD_UP, 80), PAD_UP);
        keys.poll(&released, 80);
        assert_eq!(keys.poll(&both_down, 160), vec![Key::Down]);
        vertical.note_pad(Key::Up, 150);
        assert!(vertical.accept_keyboard(Key::Down, 160));
        assert!(!vertical.accept_keyboard(Key::Up, 160));
        assert_eq!(vertical.filter_pad(&released, PAD_DOWN, 200), PAD_DOWN);
    }

    #[test]
    fn filter_keyboard_aliases_without_removing_other_controller_directions() {
        struct Keys(Key);
        impl KeyState for Keys {
            fn is_down(&self, key: Key) -> bool {
                key == self.0
            }
        }
        let mut menu = Menu::new();
        menu.open(crate::menu::Page::new(1, "Test", vec![Row::action("Adjust").with_horizontal_adjustment(true)]));
        for (key, same, other) in [
            (Key::Up, PAD_UP, PAD_RIGHT),
            (Key::Down, PAD_DOWN, PAD_LEFT),
            (Key::Left, PAD_LEFT, PAD_UP),
            (Key::Right, PAD_RIGHT, PAD_DOWN),
        ] {
            let mut pad = PadMenu::default();
            let masked = (same | other) & !keyboard_pad_aliases(&Keys(key));
            assert_eq!(masked, other);
            assert_eq!(pad.poll(same & !keyboard_pad_aliases(&Keys(key)), 1, &menu, true), (false, vec![]));
        }
    }

    #[test]
    fn host_mask_supplements_menu_buttons_without_blocking_triggers_y_or_sticks() {
        for control in PAD_PASSTHROUGH.into_iter().chain(STICKS) {
            assert!(!HOST_PAD_BLOCKED.contains(&control));
        }
        for (_, controls) in PAD_CONTROLS {
            for control in controls {
                assert!(!HOST_PAD_BLOCKED.contains(&control));
            }
        }
        for name in ["INPUT_SCRIPT_RLEFT", "INPUT_SCRIPT_SELECT", "INPUT_FRONTEND_PAUSE", "INPUT_SCRIPT_LS", "INPUT_SCRIPT_RS"] {
            assert!(HOST_PAD_BLOCKED.contains(&Control::named(name)), "{name}");
        }
    }

    #[test]
    fn controller_menu_keeps_triggers_and_y_without_unblocking_other_buttons() {
        for reading_game in [false, true] {
            for name in [
                "INPUT_ATTACK", "INPUT_AIM", "INPUT_ENTER", "INPUT_VEH_EXIT",
                "INPUT_VEH_ACCELERATE", "INPUT_VEH_BRAKE", "INPUT_VEH_MOVE_UP_ONLY",
                "INPUT_VEH_MOVE_DOWN_ONLY", "INPUT_FRONTEND_RT", "INPUT_FRONTEND_LT",
                "INPUT_FRONTEND_Y", "INPUT_SCRIPT_RT", "INPUT_SCRIPT_LT", "INPUT_SCRIPT_RUP",
                "INPUT_MOVE_LR", "INPUT_LOOK_UD",
            ] {
                assert!(!block_game_control(Control::named(name), reading_game), "{name}");
            }
            for name in [
                "INPUT_FRONTEND_X", "INPUT_SCRIPT_RLEFT", "INPUT_VEH_AIM", "INPUT_VEH_ATTACK",
                "INPUT_VEH_NEXT_RADIO", "INPUT_VEH_PREV_RADIO_TRACK", "INPUT_JUMP", "INPUT_RELOAD",
            ] {
                assert!(block_game_control(Control::named(name), reading_game), "{name}");
            }
        }
        for (_, controls) in PAD_CONTROLS {
            for control in controls {
                assert!(block_game_control(control, false));
                assert!(!block_game_control(control, true));
            }
        }
    }

    #[test]
    fn home_thread_runs_presses_at_once() {
        let mut g = ThreadGate::new(7);
        assert_eq!(g.admit(7, 0, vec![1, 0], false), (Admit::Run(vec![1, 0]), 0));
        assert_eq!(g.admit(7, 1, vec![], false), (Admit::Run(vec![]), 0));
    }

    #[test]
    fn other_threads_queue_for_the_home_thread() {
        let mut g = ThreadGate::new(7);
        assert_eq!(g.admit(9, 100, vec![2], false), (Admit::Defer { new_thread: true }, 0));
        assert_eq!(
            g.admit(9, 110, vec![2, 3], false),
            (Admit::Defer { new_thread: false }, 0),
            "a repeat isn't queued twice"
        );
        assert_eq!(
            g.admit(7, 120, vec![3, 4], false),
            (Admit::Run(vec![2, 3, 4]), 0),
            "queued first, no duplicates"
        );
        assert_eq!(g.admit(7, 130, vec![], false), (Admit::Run(vec![]), 0), "the queue is emptied");
    }

    #[test]
    fn a_quiet_home_thread_hands_over() {
        let mut g = ThreadGate::new(1);
        assert_eq!(g.admit(1, 100, vec![], false).0, Admit::Run(vec![]));
        assert_eq!(g.admit(2, 300, vec![5], false).0, Admit::Defer { new_thread: true }, "home seen recently");
        assert_eq!(g.admit(3, 100 + HOME_STALE_MS + 1, vec![], false).0, Admit::Run(vec![5]), "takes over, runs the queue");
        assert_eq!(g.moves, 1);
        assert!(matches!(g.admit(1, 700, vec![], false).0, Admit::Defer { .. }), "the old home is foreign now");
    }

    #[test]
    fn menu_responds_on_the_current_input_worker() {
        let mut g = ThreadGate::new(1);
        assert_eq!(g.admit(1, 100, vec![], false).0, Admit::Run(vec![]));
        assert_eq!(g.admit(2, 101, vec![0], true).0, Admit::Run(vec![0])); // open
        assert_eq!(g.admit(3, 102, vec![], true).0, Admit::Run(vec![])); // navigate
        assert_eq!(g.admit(1, 103, vec![0], true).0, Admit::Run(vec![0])); // close
    }

    #[test]
    fn active_script_keeps_ownership_of_menu_actions() {
        let mut g = ThreadGate::new(SCRIPT_THREAD);
        assert_eq!(g.admit(SCRIPT_THREAD, 100, vec![], false).0, Admit::Run(vec![]));
        assert_eq!(g.admit(2, 101, vec![0], true).0, Admit::Defer { new_thread: true });
        assert_eq!(g.admit(SCRIPT_THREAD, 103, vec![], true).0, Admit::Run(vec![0]));
    }

    #[test]
    fn stale_queued_presses_are_dropped() {
        // Only when no thread at all calls for that long (e.g. while the game loads).
        let mut g = ThreadGate::new(1);
        g.admit(1, 0, vec![], false);
        g.admit(2, 0, vec![0], false);
        assert_eq!(g.admit(1, QUEUED_PRESS_MAX_AGE_MS + 1, vec![1], false), (Admit::Run(vec![1]), 1));
    }

    #[test]
    fn foreign_thread_logging_is_bounded() {
        let mut g = ThreadGate::new(0);
        let new: usize = (1..=20)
            .filter(|&t| g.admit(t, 0, vec![], false).0 == Admit::Defer { new_thread: true })
            .count();
        assert_eq!(new, FOREIGN_THREADS_LOGGED);
    }
}
