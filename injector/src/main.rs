// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 DVS-code
//! gta6lens-inject: links the GTA6Lens camera mod into the running game, under whatever runs the
//! Xbox game file (darner and other VIctory-type builds). A fork of Z-ROX's `zrox-inject`
//! (GPL-3.0-or-later), changed to take the mod from the command line, never wait, refuse to take
//! the hook from another Z-ROX copy (that would silently stop its mods), and answer in one line
//! the GTA6Lens app reads.
//!
//! The patcher links a mod into a copy of the game file; this does the same link in the running
//! game's memory instead: it finds the game image inside the process (by its timestamp and size),
//! writes the linked section right after the image (rebased to where the image sits), then, with
//! every game thread paused and none inside the bytes it changes, writes the hook into the game's
//! code. Nothing on disk changes.
//!
//! ```text
//! gta6lens-inject --mod <gta6lens_cam.dll> --game <game_scarlett_master.exe> [--pid N] [--take-over]
//! gta6lens-inject --mod <gta6lens_cam.dll> --game <game_scarlett_master.exe> --check   (link only)
//! gta6lens-inject --mod <vitrainer.dll> --name VITrainer --config <settings.toml> --game ... [--pid N]
//! ```
//!
//! Last line of the output: `OK <message>` (exit 0), `BUSY <message>` (exit 3: another Z-ROX
//! copy holds the hook), `NOGAME <message>` (exit 2) or `ERROR <message>` (exit 1).

#[cfg(not(windows))]
fn main() {
    println!("ERROR GTA6Lens runs on Windows only");
    std::process::exit(1);
}

#[cfg(windows)]
fn main() {
    let (code, line) = match win::run(std::env::args().skip(1).collect()) {
        Ok(msg) => (0, format!("OK {msg}")),
        Err(win::Fail::NoGame(m)) => (2, format!("NOGAME {m}")),
        Err(win::Fail::Busy(m)) => (3, format!("BUSY {m}")),
        Err(win::Fail::Error(m)) => (1, format!("ERROR {m}")),
    };
    println!("{line}");
    std::process::exit(code);
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        CONTEXT, CONTEXT_CONTROL_AMD64, FlushInstructionCache, GetThreadContext, ReadProcessMemory, WriteProcessMemory,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS, TH32CS_SNAPTHREAD,
        THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_FREE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, PAGE_GUARD, PAGE_NOACCESS,
        VirtualAllocEx, VirtualProtectEx, VirtualQueryEx,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessId, OpenProcess, OpenThread, PROCESS_ALL_ACCESS, ResumeThread, SuspendThread, THREAD_GET_CONTEXT,
        THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME,
    };
    use zrox_layout::game::SUPPORTED;
    use zrox_patch::pe::Pe;

    const SECTION: &str = ".zrox";

    pub enum Fail {
        NoGame(String),
        Busy(String),
        Error(String),
    }

    impl From<String> for Fail {
        fn from(s: String) -> Self {
            Fail::Error(s)
        }
    }
    impl From<&str> for Fail {
        fn from(s: &str) -> Self {
            Fail::Error(s.into())
        }
    }

    struct Options {
        dll: PathBuf,
        /// The mod's name and its settings (another mod than the camera: the bundled trainer).
        name: String,
        config: Option<PathBuf>,
        game: Option<PathBuf>,
        pid: Option<u32>,
        take_over: bool,
        check: bool,
    }

    fn options(args: Vec<String>) -> Result<Options, Fail> {
        let mut o = Options { dll: PathBuf::new(), name: "gta6lens-cam".into(), config: None, game: None, pid: None, take_over: false, check: false };
        let mut it = args.into_iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--mod" => o.dll = it.next().ok_or("--mod needs a path")?.into(),
                "--name" => o.name = it.next().ok_or("--name needs a name")?,
                "--config" => o.config = Some(it.next().ok_or("--config needs a path")?.into()),
                "--game" => o.game = Some(it.next().ok_or("--game needs a path")?.into()),
                "--pid" => o.pid = Some(it.next().and_then(|v| v.parse().ok()).ok_or("--pid needs a number")?),
                "--take-over" => o.take_over = true,
                "--check" => o.check = true,
                other => return Err(format!("unknown argument {other}").into()),
            }
        }
        if o.dll.as_os_str().is_empty() {
            return Err("--mod is required".into());
        }
        Ok(o)
    }

    /// What to write: the linked section (for the game's preferred base) and the hook.
    struct Link {
        image_base: u64,
        size_of_image: u32,
        section_rva: u32,
        section: Vec<u8>,
        relocs: Vec<u32>,
        hook_site: u32,
        hook_old: Vec<u8>,
        hook_new: Vec<u8>,
        /// Where in the section the game's own first instructions are kept (then a jump back).
        trampoline: Option<usize>,
    }

    pub fn run(args: Vec<String>) -> Result<String, Fail> {
        let o = options(args)?;
        let dll = std::fs::read(&o.dll).map_err(|e| format!("cannot read the mod {}: {e}", o.dll.display()))?;
        let config = match &o.config {
            Some(p) => std::fs::read_to_string(p).map_err(|e| format!("cannot read the settings {}: {e}", p.display()))?,
            // Without settings a Z-ROX mod also logs into the game folder; nothing of ours goes there.
            None => "[vitrainer]\nlog_file = false\n".into(),
        };
        let what = Input { name: &o.name, dll: &dll, config: &config };
        if o.check {
            // Link only (no game process): proves the mod and the game file fit together.
            let game = o.game.clone().ok_or("--check needs --game")?;
            zrox_patch::find::validate_game(&game).map_err(|e| format!("{}: {e}", game.display()))?;
            let l = link(&game, &what, None)?;
            return Ok(format!("links: {} bytes, hook at {:#x}", l.section.len(), l.hook_site));
        }
        let (pid, process, base) = find_game(o.pid, SUPPORTED.timestamp, SUPPORTED.size_of_image)
            .ok_or_else(|| Fail::NoGame("GTA VI (game_scarlett_master.exe 1.0.2.1) isn't running".into()))?;
        println!("found the game in process {pid} at {base:#x}");
        let result = (|| {
            let game = match o.game.clone() {
                Some(p) => p,
                None => zrox_patch::find::game()?,
            };
            zrox_patch::find::validate_game(&game).map_err(|e| format!("{}: {e}", game.display()))?;
            println!("game file: {}", game.display());
            let first = link(&game, &what, None)?;
            let at = place(process, base, &first)?;
            let rva = (at - base) as u32;
            let link = if rva == first.section_rva { first } else { link(&game, &what, Some(rva))? };
            inject(process, base, &link, o.take_over)
        })();
        // SAFETY: our handle.
        unsafe { CloseHandle(process) };
        result
    }

    struct Input<'a> {
        name: &'a str,
        dll: &'a [u8],
        config: &'a str,
    }

    /// Links one mod alone, as the patcher would, and takes out what goes into memory.
    fn link(game: &std::path::Path, what: &Input, section_rva: Option<u32>) -> Result<Link, Fail> {
        let inputs = [zrox_patch::ModInput { name: what.name.into(), dll: what.dll, config: what.config.into() }];
        let exe = std::fs::read(game).map_err(|e| format!("cannot read {}: {e}", game.display()))?;
        let (out, report) = zrox_patch::patch_mods_at(&exe, &inputs, &SUPPORTED, section_rva).map_err(|e| e.0)?;
        let pe = Pe::parse(&exe).map_err(|e| e.0)?;
        let out_pe = Pe::parse(&out).map_err(|e| e.0)?;
        let sec = out_pe
            .sections
            .iter()
            .find(|s| s.name() == SECTION)
            .ok_or("the linked file has no .zrox section")?;
        let raw = out
            .get(sec.raw_offset as usize..(sec.raw_offset + sec.raw_size) as usize)
            .ok_or("the .zrox section runs past the file")?;
        let mut section = raw.to_vec();
        section.resize(sec.virtual_size.max(sec.raw_size) as usize, 0);
        let hook_len = report.trampoline.map_or(5, |t| (t.relocated as usize).max(5));
        let hook_old = pe.bytes(&exe, report.hook_site, hook_len).map_err(|e| e.0)?.to_vec();
        let hook_new = out_pe.bytes(&out, report.hook_site, hook_len).map_err(|e| e.0)?.to_vec();
        println!("linked {} mod(s): {} bytes, hook at {:#x}", report.mods.len(), section.len(), report.hook_site);
        Ok(Link {
            image_base: pe.image_base,
            size_of_image: pe.size_of_image,
            section_rva: sec.virtual_address,
            section,
            relocs: report.new_relocs,
            hook_site: report.hook_site,
            hook_old,
            hook_new,
            trampoline: report.trampoline.map(|t| (t.rva - sec.virtual_address) as usize),
        })
    }

    fn read(process: HANDLE, at: usize, len: usize) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; len];
        let mut got = 0usize;
        // SAFETY: `buf` holds `len` bytes.
        let ok = unsafe { ReadProcessMemory(process, at as *const c_void, buf.as_mut_ptr().cast(), len, &mut got) };
        (ok != 0 && got == len).then_some(buf)
    }

    fn write(process: HANDLE, at: usize, data: &[u8]) -> bool {
        let mut put = 0usize;
        // SAFETY: `data` holds `data.len()` bytes.
        let ok = unsafe { WriteProcessMemory(process, at as *const c_void, data.as_ptr().cast(), data.len(), &mut put) };
        ok != 0 && put == data.len()
    }

    fn query(process: HANDLE, at: usize) -> Option<MEMORY_BASIC_INFORMATION> {
        // SAFETY: a plain out struct.
        let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        let n = unsafe { VirtualQueryEx(process, at as *const c_void, &mut m, size_of::<MEMORY_BASIC_INFORMATION>()) };
        (n != 0).then_some(m)
    }

    fn u32_at(b: &[u8], o: usize) -> u32 {
        b.get(o..o + 4).map_or(0, |s| u32::from_le_bytes(s.try_into().unwrap()))
    }

    /// The game image in `process`: a region starting with this build's PE headers.
    fn find_image(process: HANDLE, timestamp: u32, size_of_image: u32) -> Option<usize> {
        let mut at = 0usize;
        while let Some(m) = query(process, at) {
            let base = m.BaseAddress as usize;
            let readable = m.State == MEM_COMMIT && m.Protect & (PAGE_GUARD | PAGE_NOACCESS) == 0 && m.Protect != 0;
            if readable && m.AllocationBase as usize == base && m.RegionSize >= 0x1000 {
                if let Some(h) = read(process, base, 0x400) {
                    let nt = u32_at(&h, 0x3C) as usize;
                    if h.starts_with(b"MZ")
                        && h.get(nt..nt + 4) == Some(b"PE\0\0".as_slice())
                        && u32_at(&h, nt + 8) == timestamp
                        && u32_at(&h, nt + 24 + 56) == size_of_image
                    {
                        return Some(base);
                    }
                }
            }
            let next = base.wrapping_add(m.RegionSize);
            if next <= at {
                break;
            }
            at = next;
        }
        None
    }

    fn processes() -> Vec<(u32, String)> {
        let mut all = Vec::new();
        // SAFETY: snapshot walk with a sized entry.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return all;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut e);
            while ok != 0 {
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                all.push((e.th32ProcessID, String::from_utf16_lossy(&e.szExeFile[..len])));
                ok = Process32NextW(snap, &mut e);
            }
            CloseHandle(snap);
        }
        all
    }

    /// The process holding the game image: `pid` if given, else the runners first (darner,
    /// VIctory), then everything else.
    fn find_game(pid: Option<u32>, timestamp: u32, size_of_image: u32) -> Option<(u32, HANDLE, usize)> {
        let me = std::process::id();
        let mut list = match pid {
            Some(p) => vec![(p, String::new())],
            None => processes(),
        };
        list.retain(|(p, _)| *p != me && *p > 4);
        list.sort_by_key(|(_, name)| {
            let n = name.to_ascii_lowercase();
            !(n.contains("darner") || n.contains("victory") || n.contains("larp") || n.contains("vodka"))
        });
        for (pid, _) in list {
            // SAFETY: plain handle open; closed below unless returned.
            let p = unsafe { OpenProcess(PROCESS_ALL_ACCESS, 0, pid) };
            if p.is_null() {
                continue;
            }
            if let Some(base) = find_image(p, timestamp, size_of_image) {
                return Some((pid, p, base));
            }
            unsafe { CloseHandle(p) };
        }
        None
    }

    /// Windows hands out new memory at 64 KiB boundaries: the first free stretch at one past the
    /// game image that holds the section, close enough for the game's 32-bit jumps to reach.
    fn place(process: HANDLE, base: usize, link: &Link) -> Result<usize, Fail> {
        const GRAIN: usize = 0x1_0000;
        let size = link.section.len();
        let mut at = (base + link.section_rva as usize).next_multiple_of(GRAIN);
        let limit = base + 0x6000_0000;
        while at + size < limit {
            let Some(m) = query(process, at) else { break };
            let end = m.BaseAddress as usize + m.RegionSize;
            if m.State == MEM_FREE && end >= at + size {
                return Ok(at);
            }
            at = end.next_multiple_of(GRAIN);
        }
        Err("no free memory near the game for the mod; nothing was changed".into())
    }

    fn inject(process: HANDLE, base: usize, link: &Link, take_over: bool) -> Result<String, Fail> {
        let site = base + link.hook_site as usize;
        let now = read(process, site, link.hook_new.len()).ok_or("cannot read the game's code")?;
        let mut next = None;
        if now != link.hook_old {
            // Another Z-ROX copy hooked here: a jump out of the game image into its section.
            let to = (now.first() == Some(&0xE9)).then(|| {
                let rel = i32::from_le_bytes(now[1..5].try_into().unwrap()) as i64;
                (site as i64 + 5 + rel) as usize
            });
            let Some(to) = to.filter(|&t| t >= base + link.size_of_image as usize) else {
                return Err("the game's code at the hook is not what this game version should have; nothing was changed".into());
            };
            if take_over {
                println!("taking over from the Z-ROX copy loaded before");
            } else if link.trampoline.is_some() {
                println!("another Z-ROX mod is there: both run");
                next = Some(to);
            } else {
                return Err(Fail::Busy("another Z-ROX mod is already in this game session".into()));
            }
        }
        let at = base + link.section_rva as usize;
        // Rebase the section's pointers from the preferred base to where the game is.
        let mut section = link.section.clone();
        let delta = (base as u64).wrapping_sub(link.image_base);
        for &r in &link.relocs {
            let o = (r - link.section_rva) as usize;
            let v = u64::from_le_bytes(section[o..o + 8].try_into().unwrap());
            section[o..o + 8].copy_from_slice(&v.wrapping_add(delta).to_le_bytes());
        }
        // Another mod's hook is there: after ours, on to it (it goes on into the game).
        if let (Some(to), Some(t)) = (next, link.trampoline) {
            let rel = i32::try_from(to as i64 - (at + t + 5) as i64)
                .map_err(|_| Fail::Busy("the other Z-ROX mod is too far away in memory to run beside".into()))?;
            section[t] = 0xE9;
            section[t + 1..t + 5].copy_from_slice(&rel.to_le_bytes());
        }
        // SAFETY: a fresh region in the game process at exactly `at`.
        let got = unsafe {
            VirtualAllocEx(process, at as *const c_void, section.len(), MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE)
        };
        if got as usize != at {
            return Err(format!("could not get memory at {at:#x} in the game; nothing was changed").into());
        }
        if !write(process, at, &section) {
            return Err("could not write the mod into the game's memory".into());
        }
        println!("mod written at {at:#x} ({} bytes, {} pointers rebased)", section.len(), link.relocs.len());
        hook(process, site, link)?;
        Ok(format!("mod loaded at {at:#x}"))
    }

    /// Writes the hook with every game thread paused, none of them inside the bytes it changes.
    fn hook(process: HANDLE, site: usize, link: &Link) -> Result<(), Fail> {
        // SAFETY: our process handle.
        let pid = unsafe { GetProcessId(process) };
        let len = link.hook_new.len();
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let threads = suspend_all(pid);
            let inside = threads.iter().any(|&t| rip(t).is_some_and(|r| r > site && r < site + len));
            if !inside {
                let mut old = 0u32;
                // SAFETY: the game's own code page; protection restored after.
                let ok = unsafe { VirtualProtectEx(process, site as *const c_void, len, PAGE_EXECUTE_READWRITE, &mut old) != 0 }
                    && write(process, site, &link.hook_new);
                unsafe {
                    let mut tmp = 0u32;
                    if old != 0 {
                        VirtualProtectEx(process, site as *const c_void, len, old, &mut tmp);
                    }
                    FlushInstructionCache(process, site as *const c_void, len);
                }
                resume_all(threads);
                return if ok { Ok(()) } else { Err("could not write the hook into the game's code".into()) };
            }
            resume_all(threads);
            if Instant::now() > until {
                return Err("a game thread stayed inside the hooked code; try again".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn suspend_all(pid: u32) -> Vec<HANDLE> {
        let mut out = Vec::new();
        // SAFETY: snapshot walk; each opened thread is suspended and kept for `resume_all`.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snap == INVALID_HANDLE_VALUE {
                return out;
            }
            let mut e: THREADENTRY32 = std::mem::zeroed();
            e.dwSize = size_of::<THREADENTRY32>() as u32;
            let mut ok = Thread32First(snap, &mut e);
            while ok != 0 {
                if e.th32OwnerProcessID == pid {
                    let t = OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, 0, e.th32ThreadID);
                    if !t.is_null() {
                        if SuspendThread(t) != u32::MAX {
                            out.push(t);
                        } else {
                            CloseHandle(t);
                        }
                    }
                }
                ok = Thread32Next(snap, &mut e);
            }
            CloseHandle(snap);
        }
        out
    }

    fn resume_all(threads: Vec<HANDLE>) {
        for t in threads {
            // SAFETY: threads we suspended.
            unsafe {
                ResumeThread(t);
                CloseHandle(t);
            }
        }
    }

    fn rip(thread: HANDLE) -> Option<usize> {
        // SAFETY: an aligned CONTEXT asking for the control registers only.
        let mut c: CONTEXT = unsafe { std::mem::zeroed() };
        c.ContextFlags = CONTEXT_CONTROL_AMD64;
        (unsafe { GetThreadContext(thread, &mut c) } != 0).then_some(c.Rip as usize)
    }
}
