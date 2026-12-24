//! Logging: each line goes to the debugger channel (`OutputDebugStringA`, which debuggers and most
//! compatibility layers show) and, when it could be opened, to `zrox.log` next to the game.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use crate::sys::{self, File, Mutex, WidePath};

struct Sink {
    file: Option<File>,
    /// A file written with the host's own file functions ([`init_host`]).
    host: Option<usize>,
    t0: u64,
}

static SINK: Mutex<Sink> = Mutex::new(Sink { file: None, host: None, t0: 0 });

/// Also writes every line to `path` on the host (appended, so a copy loaded after another keeps
/// the earlier lines), through the host's own file functions. `false` if it can't be opened.
pub fn init_host(path: &str) -> bool {
    let h = crate::win32::open_append(path);
    SINK.lock().host = h;
    h.is_some()
}

/// Starts the log. With a path, lines also go to that file (created fresh).
pub fn init(path: Option<&WidePath>) {
    let mut s = SINK.lock();
    s.t0 = sys::now_ms();
    s.file = path.and_then(File::create);
}

/// Whether lines are going to a file.
pub fn has_file() -> bool {
    SINK.lock().file.is_some()
}

/// Writes one line, prefixed with the time since [`init`].
pub fn write(msg: &str) {
    let mut s = SINK.lock();
    let t = sys::now_ms().saturating_sub(s.t0);
    let mut line = String::with_capacity(msg.len() + 16);
    let _ = write!(line, "[{:>6}.{:03}] {msg}\r\n", t / 1000, t % 1000);
    if let Some(f) = s.file.as_mut() {
        if f.write(line.as_bytes()) {
            f.flush();
        } else {
            s.file = None;
        }
    }
    if let Some(h) = s.host {
        if !crate::win32::write_handle(h, line.as_bytes()) {
            s.host = None;
        }
    }
    drop(s);
    let mut dbg: Vec<u8> = Vec::with_capacity(line.len() + 8);
    dbg.extend_from_slice(b"zrox: ");
    dbg.extend(line.bytes().filter(|&b| b != 0));
    dbg.push(0);
    sys::debug_string(&dbg);
}

/// Writes one formatted line.
pub fn write_fmt(args: core::fmt::Arguments<'_>) {
    match args.as_str() {
        Some(s) => write(s),
        None => write(&alloc::fmt::format(args)),
    }
}

/// `format!`-style logging to `zrox.log`.
#[macro_export]
macro_rules! log {
    ($($t:tt)*) => { $crate::log::write_fmt(::core::format_args!($($t)*)) };
}

/// Logs a panic without allocating (the heap may be what failed).
pub fn fatal(info: &core::panic::PanicInfo) {
    let mut buf = [0u8; 512];
    let mut w = FixedBuf { b: &mut buf, n: 0 };
    let _ = write!(w, "zrox: FATAL: {info}\r\n");
    let n = w.n.min(buf.len() - 1);
    buf[n] = 0;
    sys::debug_string(&buf[..=n]);
    let mut s = SINK.lock();
    if let Some(f) = s.file.as_mut() {
        f.write(&buf[..n]);
        f.flush();
    }
    if let Some(h) = s.host {
        crate::win32::write_handle(h, &buf[..n]);
    }
}

struct FixedBuf<'a> {
    b: &'a mut [u8],
    n: usize,
}

impl Write for FixedBuf<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let room = self.b.len().saturating_sub(self.n + 1);
        let k = s.len().min(room);
        self.b[self.n..self.n + k].copy_from_slice(&s.as_bytes()[..k]);
        self.n += k;
        Ok(())
    }
}
