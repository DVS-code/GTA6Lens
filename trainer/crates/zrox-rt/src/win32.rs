//! Host Win32 API resolution from the Windows x64 PEB.
//!
//! Z-ROX mods are freestanding images with no import table of their own. Most OS
//! calls go through the game's IAT (`crate::sys`), which only exposes what the
//! Xbox title itself imports. When a mod needs host Win32 APIs that the title
//! does not import (such as `VirtualProtect`, `FlushInstructionCache`,
//! `GetAsyncKeyState`, or window subclassing), this module resolves them
//! directly from the host process's loaded DLLs via `gs:[0x60]` (`PEB.Ldr`).
//!
//! On non-Windows or non-x86_64 targets (such as host unit tests on macOS/Linux),
//! all helpers compile as safe stubs that return `None` / `false` / `0`.

use alloc::string::String;
use core::ffi::c_void;

/// The folder (with a trailing `\\`) where the mod keeps its files on the host, written with the
/// host's own file functions; empty: through the game's (see [`set_data_dir`]).
static DATA_DIR: crate::sys::Mutex<String> = crate::sys::Mutex::new(String::new());

/// Makes mod files (settings, store) go to `dir` on the host, through the host's own file
/// functions: a compatibility layer such as VIctory may redirect or refuse the game's.
pub fn set_data_dir(dir: &str) {
    let mut d = DATA_DIR.lock();
    d.clear();
    d.push_str(dir);
    if !d.is_empty() && !d.ends_with('\\') {
        d.push('\\');
    }
}

/// The folder set with [`set_data_dir`], if any.
pub fn data_dir() -> Option<String> {
    let d = DATA_DIR.lock();
    (!d.is_empty()).then(|| d.clone())
}

/// Older data folders (each with a trailing `\\`) whose saved files are moved into
/// [`data_dir`] the first time it lacks them.
static LEGACY_DATA_DIRS: crate::sys::Mutex<alloc::vec::Vec<String>> = crate::sys::Mutex::new(alloc::vec::Vec::new());

/// Sets the older data folders [`legacy_data_dirs`] reports.
pub fn set_legacy_data_dirs(dirs: alloc::vec::Vec<String>) {
    *LEGACY_DATA_DIRS.lock() = dirs;
}

/// The older data folders to migrate saved files from.
pub fn legacy_data_dirs() -> alloc::vec::Vec<String> {
    LEGACY_DATA_DIRS.lock().clone()
}

/// Creates `path` and every missing folder above it. `true` if it exists now.
pub fn create_host_dir_all(path: &str) -> bool {
    let path = path.trim_end_matches('\\');
    if path.is_empty() {
        return false;
    }
    // Skip the drive (`C:`) or the UNC share (`\\\\server\\share`): those can't be created.
    let skip = if path.starts_with("\\\\") { 4 } else { 1 };
    let mut done = String::new();
    for (i, part) in path.split('\\').enumerate() {
        if i > 0 {
            done.push('\\');
        }
        done.push_str(part);
        if i >= skip && !part.is_empty() && !create_host_dir(&done) {
            return false;
        }
    }
    create_host_dir(path)
}

pub type Hwnd = *mut c_void;
pub type Handle = *mut c_void;

pub const GWLP_WNDPROC: i32 = -4;
pub const WM_MOUSEWHEEL: u32 = 0x020A;

pub const MEM_COMMIT: u32 = 0x1000;
pub const MEM_RESERVE: u32 = 0x2000;
pub const MEM_RELEASE: u32 = 0x8000;
pub const PAGE_READWRITE: u32 = 0x04;
pub const PAGE_EXECUTE_READ: u32 = 0x20;
pub const PAGE_EXECUTE_READWRITE: u32 = 0x40;

/// Resolved host Win32 function pointers.
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub struct Win32Api {
    pub virtual_alloc: unsafe extern "system" fn(*const c_void, usize, u32, u32) -> *mut c_void,
    pub virtual_free: unsafe extern "system" fn(*mut c_void, usize, u32) -> i32,
    pub virtual_protect: unsafe extern "system" fn(*const c_void, usize, u32, *mut u32) -> i32,
    pub flush_instruction_cache: unsafe extern "system" fn(Handle, *const c_void, usize) -> i32,
    pub get_current_process: unsafe extern "system" fn() -> Handle,
    pub get_current_process_id: unsafe extern "system" fn() -> u32,
    pub get_environment_variable_w: unsafe extern "system" fn(*const u16, *mut u16, u32) -> u32,
    pub get_async_key_state: unsafe extern "system" fn(i32) -> i16,
    pub get_foreground_window: unsafe extern "system" fn() -> Hwnd,
    pub get_window_thread_process_id: unsafe extern "system" fn(Hwnd, *mut u32) -> u32,
    pub get_window_long_ptr_w: unsafe extern "system" fn(Hwnd, i32) -> isize,
    pub set_window_long_ptr_w: unsafe extern "system" fn(Hwnd, i32, isize) -> isize,
    pub call_window_proc_w: unsafe extern "system" fn(isize, Hwnd, u32, usize, isize) -> isize,
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod imp {
    use super::*;
    use alloc::vec::Vec;
    use core::cell::UnsafeCell;
    use core::mem::MaybeUninit;
    use core::sync::atomic::{AtomicU8, Ordering};

    struct ApiCell(UnsafeCell<MaybeUninit<Win32Api>>);
    unsafe impl Sync for ApiCell {}

    // 0 = uninit, 1 = initializing, 2 = ready, 3 = failed
    static API_STATE: AtomicU8 = AtomicU8::new(0);
    static API_CELL: ApiCell = ApiCell(UnsafeCell::new(MaybeUninit::uninit()));

    /// Returns the cached host Win32 API table, resolving it once from the PEB.
    /// Returns `None` if any required module or export cannot be resolved.
    pub fn api() -> Option<&'static Win32Api> {
        loop {
            match API_STATE.load(Ordering::Acquire) {
                2 => {
                    // SAFETY: initialized before state transitioned to 2.
                    return Some(unsafe { (*API_CELL.0.get()).assume_init_ref() });
                }
                3 => return None,
                0 => {
                    if API_STATE
                        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        match unsafe { resolve_all() } {
                            Some(resolved) => {
                                // SAFETY: we own state 1 exclusively.
                                unsafe { (*API_CELL.0.get()).write(resolved) };
                                API_STATE.store(2, Ordering::Release);
                                return Some(unsafe { (*API_CELL.0.get()).assume_init_ref() });
                            }
                            None => {
                                API_STATE.store(3, Ordering::Release);
                                return None;
                            }
                        }
                    }
                }
                _ => core::hint::spin_loop(),
            }
        }
    }

    /// Reads the current process's PEB pointer from `gs:[0x60]`.
    #[inline]
    unsafe fn peb_ptr() -> *const u8 {
        let peb: *const u8;
        core::arch::asm!(
            "mov {}, gs:[0x60]",
            out(reg) peb,
            options(nostack, pure, readonly)
        );
        peb
    }

    fn utf16_eq_ascii_ignore_case(wide: &[u16], ascii: &str) -> bool {
        let bytes = ascii.as_bytes();
        if wide.len() != bytes.len() {
            return false;
        }
        for (&w, &b) in wide.iter().zip(bytes.iter()) {
            if w > 0x7F || (w as u8).to_ascii_lowercase() != b.to_ascii_lowercase() {
                return false;
            }
        }
        true
    }

    /// Finds a loaded module's base address by `BaseDllName` (case-insensitive) via `PEB.Ldr`.
    ///
    /// # Safety
    /// Must only be called in a Windows x64 process.
    pub unsafe fn find_module(name: &str) -> Option<*const u8> {
        let peb = peb_ptr();
        if peb.is_null() {
            return None;
        }
        // PEB.Ldr at +0x18
        let ldr = *(peb.add(0x18) as *const *const u8);
        if ldr.is_null() {
            return None;
        }
        // PEB_LDR_DATA.InMemoryOrderModuleList at +0x20
        let head = ldr.add(0x20);
        let mut cur = *(head as *const *const u8);
        for _ in 0..4096 {
            if cur.is_null() || cur == head {
                break;
            }
            // Relative to LDR_DATA_TABLE_ENTRY.InMemoryOrderLinks (+0x10):
            //   DllBase      at +0x30 - 0x10 = +0x20
            //   BaseDllName  at +0x58 - 0x10 = +0x48 (UNICODE_STRING: u16 Length, u16 MaxLength, u32 pad, *const u16 Buffer)
            let dll_base = *(cur.add(0x20) as *const *const u8);
            let name_len_bytes = *(cur.add(0x48) as *const u16) as usize;
            let name_buf = *(cur.add(0x50) as *const *const u16);
            if !dll_base.is_null() && !name_buf.is_null() && name_len_bytes >= 2 {
                let wide = core::slice::from_raw_parts(name_buf, name_len_bytes / 2);
                if utf16_eq_ascii_ignore_case(wide, name) {
                    return Some(dll_base);
                }
            }
            cur = *(cur as *const *const u8);
        }
        None
    }

    /// The full host path of the loaded module whose image starts at `base`
    /// (`LDR_DATA_TABLE_ENTRY.FullDllName`), via `PEB.Ldr`.
    ///
    /// # Safety
    /// Must only be called in a Windows x64 process.
    pub unsafe fn module_path(base: usize) -> Option<String> {
        let peb = peb_ptr();
        if peb.is_null() || base == 0 {
            return None;
        }
        let ldr = *(peb.add(0x18) as *const *const u8);
        if ldr.is_null() {
            return None;
        }
        let head = ldr.add(0x20);
        let mut cur = *(head as *const *const u8);
        for _ in 0..4096 {
            if cur.is_null() || cur == head {
                break;
            }
            // Relative to InMemoryOrderLinks (+0x10): DllBase at +0x20, FullDllName at +0x38
            // (UNICODE_STRING: u16 Length, u16 MaxLength, u32 pad, *const u16 Buffer).
            let dll_base = *(cur.add(0x20) as *const usize);
            if dll_base == base {
                let len = *(cur.add(0x38) as *const u16) as usize;
                let buf = *(cur.add(0x40) as *const *const u16);
                if buf.is_null() || len < 2 {
                    return None;
                }
                return Some(String::from_utf16_lossy(core::slice::from_raw_parts(buf, len / 2)));
            }
            cur = *(cur as *const *const u8);
        }
        None
    }

    unsafe fn cstr_eq(ptr: *const u8, target: &[u8]) -> bool {
        for (i, &b) in target.iter().enumerate() {
            if *ptr.add(i) != b {
                return false;
            }
        }
        *ptr.add(target.len()) == 0
    }

    unsafe fn find_export_depth(
        module_base: *const u8,
        name: &str,
        depth: u8,
    ) -> Option<*const c_void> {
        if module_base.is_null() || depth > 4 {
            return None;
        }
        // DOS header magic "MZ"
        if *(module_base as *const u16) != 0x5A4D {
            return None;
        }
        let e_lfanew = *(module_base.add(0x3C) as *const u32) as usize;
        let nt = module_base.add(e_lfanew);
        // PE signature "PE\0\0"
        if *(nt as *const u32) != 0x0000_4550 {
            return None;
        }
        // Optional header magic PE32+ (0x020B) at nt + 0x18
        if *(nt.add(0x18) as *const u16) != 0x020B {
            return None;
        }
        // NumberOfRvaAndSizes at nt + 0x84
        let num_dirs = *(nt.add(0x84) as *const u32);
        if num_dirs == 0 {
            return None;
        }
        // Export Directory DataDirectory[0] at nt + 0x88
        let export_rva = *(nt.add(0x88) as *const u32) as usize;
        let export_size = *(nt.add(0x8C) as *const u32) as usize;
        if export_rva == 0 || export_size == 0 {
            return None;
        }

        let exp = module_base.add(export_rva);
        let num_funcs = *(exp.add(0x14) as *const u32) as usize;
        let num_names = *(exp.add(0x18) as *const u32) as usize;
        let funcs_rva = *(exp.add(0x1C) as *const u32) as usize;
        let names_rva = *(exp.add(0x20) as *const u32) as usize;
        let ords_rva = *(exp.add(0x24) as *const u32) as usize;
        if num_funcs == 0 || num_names == 0 || funcs_rva == 0 || names_rva == 0 || ords_rva == 0 {
            return None;
        }

        let funcs = module_base.add(funcs_rva) as *const u32;
        let names = module_base.add(names_rva) as *const u32;
        let ords = module_base.add(ords_rva) as *const u16;
        let target = name.as_bytes();

        for i in 0..num_names {
            let name_rva = *names.add(i) as usize;
            if name_rva == 0 {
                continue;
            }
            let sym_ptr = module_base.add(name_rva);
            if cstr_eq(sym_ptr, target) {
                let ord = *ords.add(i) as usize;
                if ord >= num_funcs {
                    return None;
                }
                let func_rva = *funcs.add(ord) as usize;
                if func_rva == 0 {
                    return None;
                }
                // Forwarded export: RVA falls inside the export directory table.
                if func_rva >= export_rva && func_rva < export_rva + export_size {
                    return resolve_forwarder(module_base.add(func_rva), depth + 1);
                }
                return Some(module_base.add(func_rva) as *const c_void);
            }
        }
        None
    }

    unsafe fn resolve_forwarder(fwd_ptr: *const u8, depth: u8) -> Option<*const c_void> {
        let mut len = 0usize;
        while len < 256 && *fwd_ptr.add(len) != 0 {
            len += 1;
        }
        let fwd = core::str::from_utf8(core::slice::from_raw_parts(fwd_ptr, len)).ok()?;
        let dot = fwd.rfind('.')?;
        let dll_stem = &fwd[..dot];
        let sym = &fwd[dot + 1..];
        if dll_stem.is_empty() || sym.is_empty() || sym.starts_with('#') {
            return None;
        }
        let mut dll_name = String::with_capacity(dll_stem.len() + 4);
        dll_name.push_str(dll_stem);
        if !dll_stem.ends_with(".dll") && !dll_stem.ends_with(".DLL") {
            dll_name.push_str(".dll");
        }
        let target_base = find_module(&dll_name)?;
        find_export_depth(target_base, sym, depth)
    }

    /// Resolves a named export from a loaded PE32+ module (following forwarded exports).
    ///
    /// # Safety
    /// `module_base` must point to a mapped PE32+ image.
    pub unsafe fn find_export(module_base: *const u8, name: &str) -> Option<*const c_void> {
        find_export_depth(module_base, name, 0)
    }

    /// Resolves a named export from a loaded module by DLL name (case-insensitive).
    ///
    /// # Safety
    /// Must only be called in a Windows x64 process.
    pub unsafe fn resolve_proc(module: &str, name: &str) -> Option<*const c_void> {
        let base = find_module(module)?;
        find_export(base, name)
    }

    unsafe fn resolve_kernel(
        kernelbase: Option<*const u8>,
        kernel32: Option<*const u8>,
        name: &str,
    ) -> Option<*const c_void> {
        if let Some(kb) = kernelbase {
            if let Some(p) = find_export(kb, name) {
                return Some(p);
            }
        }
        if let Some(k32) = kernel32 {
            if let Some(p) = find_export(k32, name) {
                return Some(p);
            }
        }
        None
    }

    unsafe fn resolve_all() -> Option<Win32Api> {
        let kernelbase = find_module("kernelbase.dll");
        let kernel32 = find_module("kernel32.dll");
        let user32 = find_module("user32.dll")?;

        let virtual_alloc = resolve_kernel(kernelbase, kernel32, "VirtualAlloc")?;
        let virtual_free = resolve_kernel(kernelbase, kernel32, "VirtualFree")?;
        let virtual_protect = resolve_kernel(kernelbase, kernel32, "VirtualProtect")?;
        let flush_instruction_cache =
            resolve_kernel(kernelbase, kernel32, "FlushInstructionCache")?;
        let get_current_process = resolve_kernel(kernelbase, kernel32, "GetCurrentProcess")?;
        let get_current_process_id = resolve_kernel(kernelbase, kernel32, "GetCurrentProcessId")?;
        let get_environment_variable_w =
            resolve_kernel(kernelbase, kernel32, "GetEnvironmentVariableW")?;

        let get_async_key_state = find_export(user32, "GetAsyncKeyState")?;
        let get_foreground_window = find_export(user32, "GetForegroundWindow")?;
        let get_window_thread_process_id = find_export(user32, "GetWindowThreadProcessId")?;
        let get_window_long_ptr_w = find_export(user32, "GetWindowLongPtrW")?;
        let set_window_long_ptr_w = find_export(user32, "SetWindowLongPtrW")?;
        let call_window_proc_w = find_export(user32, "CallWindowProcW")?;

        Some(Win32Api {
            virtual_alloc: core::mem::transmute(virtual_alloc),
            virtual_free: core::mem::transmute(virtual_free),
            virtual_protect: core::mem::transmute(virtual_protect),
            flush_instruction_cache: core::mem::transmute(flush_instruction_cache),
            get_current_process: core::mem::transmute(get_current_process),
            get_current_process_id: core::mem::transmute(get_current_process_id),
            get_environment_variable_w: core::mem::transmute(get_environment_variable_w),
            get_async_key_state: core::mem::transmute(get_async_key_state),
            get_foreground_window: core::mem::transmute(get_foreground_window),
            get_window_thread_process_id: core::mem::transmute(get_window_thread_process_id),
            get_window_long_ptr_w: core::mem::transmute(get_window_long_ptr_w),
            set_window_long_ptr_w: core::mem::transmute(set_window_long_ptr_w),
            call_window_proc_w: core::mem::transmute(call_window_proc_w),
        })
    }

    /// Reads a Windows environment variable via `GetEnvironmentVariableW`.
    pub fn env_var(name: &str) -> Option<String> {
        let api = api()?;
        let mut wide_name: Vec<u16> = name.encode_utf16().collect();
        wide_name.push(0);
        let mut buf = [0u16; 256];
        // SAFETY: valid NUL-terminated UTF-16 name and writable output buffer.
        let n = unsafe {
            (api.get_environment_variable_w)(wide_name.as_ptr(), buf.as_mut_ptr(), buf.len() as u32)
        } as usize;
        if n == 0 || n >= buf.len() {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..n]))
    }

    /// Returns whether virtual key `vk` is currently held down (`GetAsyncKeyState(vk) < 0`).
    #[inline]
    pub fn async_key_down(vk: i32) -> bool {
        let Some(api) = api() else {
            return false;
        };
        // SAFETY: plain Win32 key-state query.
        unsafe { (api.get_async_key_state)(vk) < 0 }
    }

    /// Returns the foreground window handle if it belongs to the current process.
    pub fn focused_window() -> Option<Hwnd> {
        let api = api()?;
        let mut pid = 0u32;
        // SAFETY: plain Win32 foreground query.
        unsafe {
            let hwnd = (api.get_foreground_window)();
            if hwnd.is_null() {
                return None;
            }
            (api.get_window_thread_process_id)(hwnd, &mut pid);
            (pid == (api.get_current_process_id)()).then_some(hwnd)
        }
    }

    /// Reads `GetWindowLongPtrW(hwnd, index)`.
    ///
    /// # Safety
    /// `hwnd` must be a valid window handle.
    pub unsafe fn get_window_long_ptr(hwnd: Hwnd, index: i32) -> isize {
        let Some(api) = api() else {
            return 0;
        };
        (api.get_window_long_ptr_w)(hwnd, index)
    }

    /// Writes `SetWindowLongPtrW(hwnd, index, new_val)`.
    ///
    /// # Safety
    /// `hwnd` must be a valid window handle and `new_val` must be valid for `index`.
    pub unsafe fn set_window_long_ptr(hwnd: Hwnd, index: i32, new_val: isize) -> isize {
        let Some(api) = api() else {
            return 0;
        };
        (api.set_window_long_ptr_w)(hwnd, index, new_val)
    }

    /// Forwards a window message to `CallWindowProcW`.
    ///
    /// # Safety
    /// `prev` must be a valid previous `WNDPROC` for `hwnd`.
    pub unsafe fn call_window_proc(
        prev: isize,
        hwnd: Hwnd,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        let Some(api) = api() else {
            return 0;
        };
        (api.call_window_proc_w)(prev, hwnd, msg, wparam, lparam)
    }

    /// Returns `GetCurrentProcessId()`.
    pub fn current_process_id() -> u32 {
        let Some(api) = api() else {
            return 0;
        };
        unsafe { (api.get_current_process_id)() }
    }

    type CreateFileW = unsafe extern "system" fn(*const u16, u32, u32, *mut c_void, u32, u32, *mut c_void) -> Handle;
    type WriteFile = unsafe extern "system" fn(Handle, *const u8, u32, *mut u32, *mut c_void) -> i32;

    /// Opens (or creates) a file on the host for appending, with the host's own `CreateFileW`:
    /// not the game's file functions, which a compatibility layer may redirect. The handle as
    /// `usize`, or `None`.
    pub fn open_append(path: &str) -> Option<usize> {
        const FILE_APPEND_DATA: u32 = 0x0004;
        const SHARE_READ_WRITE: u32 = 0x0001 | 0x0002;
        const OPEN_ALWAYS: u32 = 4;
        const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
        // SAFETY: modules already loaded in this process; the export has this signature.
        let create: CreateFileW = unsafe {
            let f = resolve_kernel(find_module("kernelbase.dll"), find_module("kernel32.dll"), "CreateFileW")?;
            core::mem::transmute(f)
        };
        let mut wide: Vec<u16> = path.encode_utf16().collect();
        wide.push(0);
        // SAFETY: a NUL-terminated path; no security attributes or template.
        let h = unsafe {
            create(
                wide.as_ptr(),
                FILE_APPEND_DATA,
                SHARE_READ_WRITE,
                core::ptr::null_mut(),
                OPEN_ALWAYS,
                FILE_ATTRIBUTE_NORMAL,
                core::ptr::null_mut(),
            )
        };
        let h = h as usize;
        (h != 0 && h != usize::MAX).then_some(h)
    }

    /// Writes `data` to a new file on the host (replacing one that is there), with the host's own
    /// file functions. `false` if it couldn't be written.
    pub fn write_new_file(path: &str, data: &[u8]) -> bool {
        const GENERIC_WRITE: u32 = 0x4000_0000;
        const CREATE_ALWAYS: u32 = 2;
        const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
        // SAFETY: modules already loaded in this process; the exports have these signatures.
        let (create, close): (CreateFileW, unsafe extern "system" fn(Handle) -> i32) = unsafe {
            let kb = find_module("kernelbase.dll");
            let k32 = find_module("kernel32.dll");
            let Some(c) = resolve_kernel(kb, k32, "CreateFileW") else { return false };
            let Some(x) = resolve_kernel(kb, k32, "CloseHandle") else { return false };
            (core::mem::transmute(c), core::mem::transmute(x))
        };
        let mut wide: Vec<u16> = path.encode_utf16().collect();
        wide.push(0);
        // SAFETY: a NUL-terminated path; no security attributes or template.
        let h = unsafe {
            create(wide.as_ptr(), GENERIC_WRITE, 0, core::ptr::null_mut(), CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, core::ptr::null_mut())
        };
        if h.is_null() || h as usize == usize::MAX {
            return false;
        }
        let mut ok = true;
        for chunk in data.chunks(1 << 20) {
            ok &= write_handle(h as usize, chunk);
        }
        // SAFETY: the handle we opened.
        unsafe { close(h) };
        ok
    }

    fn wide(path: &str) -> Vec<u16> {
        let mut w: Vec<u16> = path.encode_utf16().collect();
        w.push(0);
        w
    }

    /// A kernel export by name (kernelbase first), from modules already loaded.
    fn kfn(name: &str) -> Option<*const c_void> {
        // SAFETY: only loaded modules are looked at.
        unsafe { resolve_kernel(find_module("kernelbase.dll"), find_module("kernel32.dll"), name) }
    }

    /// Reads a whole file on the host (up to `max` bytes) with the host's own file functions.
    pub fn read_host_file(path: &str, max: usize) -> Option<Vec<u8>> {
        const GENERIC_READ: u32 = 0x8000_0000;
        const SHARE_READ_WRITE: u32 = 0x0001 | 0x0002;
        const OPEN_EXISTING: u32 = 3;
        type ReadFile = unsafe extern "system" fn(Handle, *mut u8, u32, *mut u32, *mut c_void) -> i32;
        // SAFETY: the exports have these signatures.
        let (create, read, close): (CreateFileW, ReadFile, unsafe extern "system" fn(Handle) -> i32) = unsafe {
            (core::mem::transmute(kfn("CreateFileW")?), core::mem::transmute(kfn("ReadFile")?), core::mem::transmute(kfn("CloseHandle")?))
        };
        let w = wide(path);
        // SAFETY: a NUL-terminated path.
        let h = unsafe { create(w.as_ptr(), GENERIC_READ, SHARE_READ_WRITE, core::ptr::null_mut(), OPEN_EXISTING, 0x80, core::ptr::null_mut()) };
        if h.is_null() || h as usize == usize::MAX {
            return None;
        }
        let mut out = Vec::new();
        let mut buf = [0u8; 16384];
        loop {
            let mut got = 0u32;
            // SAFETY: `buf` holds its length.
            let ok = unsafe { read(h, buf.as_mut_ptr(), buf.len() as u32, &mut got, core::ptr::null_mut()) } != 0;
            if !ok || got == 0 || out.len() + got as usize > max {
                break;
            }
            out.extend_from_slice(&buf[..got as usize]);
        }
        // SAFETY: the handle we opened.
        unsafe { close(h) };
        Some(out)
    }

    /// Creates a folder on the host (fine if it is there already). `true` if it exists now.
    pub fn create_host_dir(path: &str) -> bool {
        type CreateDirectoryW = unsafe extern "system" fn(*const u16, *mut c_void) -> i32;
        type GetFileAttributesW = unsafe extern "system" fn(*const u16) -> u32;
        let (Some(c), Some(a)) = (kfn("CreateDirectoryW"), kfn("GetFileAttributesW")) else { return false };
        // SAFETY: the exports have these signatures.
        let (create, attrs): (CreateDirectoryW, GetFileAttributesW) = unsafe { (core::mem::transmute(c), core::mem::transmute(a)) };
        let w = wide(path);
        // SAFETY: a NUL-terminated path.
        unsafe {
            create(w.as_ptr(), core::ptr::null_mut());
            let at = attrs(w.as_ptr());
            at != u32::MAX && at & 0x10 != 0
        }
    }

    /// Writes a file on the host safely: to `<path>.tmp` first, then swapped in.
    pub fn write_host_file_atomic(path: &str, data: &[u8]) -> bool {
        type MoveFileExW = unsafe extern "system" fn(*const u16, *const u16, u32) -> i32;
        let tmp = alloc::format!("{path}.tmp");
        if !write_new_file(&tmp, data) {
            return false;
        }
        let Some(m) = kfn("MoveFileExW") else { return false };
        // SAFETY: the export has this signature; NUL-terminated paths. 1 | 8: replace, write through.
        let mv: MoveFileExW = unsafe { core::mem::transmute(m) };
        unsafe { mv(wide(&tmp).as_ptr(), wide(path).as_ptr(), 1 | 8) != 0 }
    }

    /// Deletes a file on the host. `true` if it was deleted.
    pub fn delete_host_file(path: &str) -> bool {
        type DeleteFileW = unsafe extern "system" fn(*const u16) -> i32;
        let Some(d) = kfn("DeleteFileW") else { return false };
        // SAFETY: the export has this signature; a NUL-terminated path.
        let del: DeleteFileW = unsafe { core::mem::transmute(d) };
        unsafe { del(wide(path).as_ptr()) != 0 }
    }

    /// Writes `data` to a handle from [`open_append`]. `false` if the write failed.
    pub fn write_handle(handle: usize, data: &[u8]) -> bool {
        static WRITE: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
        let mut f = WRITE.load(Ordering::Acquire);
        if f == 0 {
            // SAFETY: modules already loaded in this process.
            let Some(p) = (unsafe { resolve_kernel(find_module("kernelbase.dll"), find_module("kernel32.dll"), "WriteFile") }) else {
                return false;
            };
            f = p as usize;
            WRITE.store(f, Ordering::Release);
        }
        // SAFETY: `WriteFile`'s address; a handle we opened; `data` holds `len` bytes.
        let write: WriteFile = unsafe { core::mem::transmute(f) };
        let mut done = 0u32;
        unsafe { write(handle as Handle, data.as_ptr(), data.len() as u32, &mut done, core::ptr::null_mut()) != 0 }
    }
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
mod imp {
    use super::*;

    pub unsafe fn find_module(_name: &str) -> Option<*const u8> {
        None
    }

    pub unsafe fn module_path(_base: usize) -> Option<String> {
        None
    }

    pub unsafe fn find_export(_module_base: *const u8, _name: &str) -> Option<*const c_void> {
        None
    }

    pub unsafe fn resolve_proc(_module: &str, _name: &str) -> Option<*const c_void> {
        None
    }

    pub fn env_var(_name: &str) -> Option<String> {
        None
    }

    pub fn async_key_down(_vk: i32) -> bool {
        false
    }

    pub fn focused_window() -> Option<Hwnd> {
        None
    }

    pub unsafe fn get_window_long_ptr(_hwnd: Hwnd, _index: i32) -> isize {
        0
    }

    pub unsafe fn set_window_long_ptr(_hwnd: Hwnd, _index: i32, _new_val: isize) -> isize {
        0
    }

    pub unsafe fn call_window_proc(
        _prev: isize,
        _hwnd: Hwnd,
        _msg: u32,
        _wparam: usize,
        _lparam: isize,
    ) -> isize {
        0
    }

    pub fn current_process_id() -> u32 {
        0
    }

    pub fn open_append(_path: &str) -> Option<usize> {
        None
    }

    pub fn write_handle(_handle: usize, _data: &[u8]) -> bool {
        false
    }

    pub fn write_new_file(_path: &str, _data: &[u8]) -> bool {
        false
    }

    pub fn read_host_file(_path: &str, _max: usize) -> Option<alloc::vec::Vec<u8>> {
        None
    }

    pub fn create_host_dir(_path: &str) -> bool {
        false
    }

    pub fn write_host_file_atomic(_path: &str, _data: &[u8]) -> bool {
        false
    }

    pub fn delete_host_file(_path: &str) -> bool {
        false
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub use imp::api;
pub use imp::{
    async_key_down, call_window_proc, current_process_id, env_var, find_export, find_module,
    focused_window, get_window_long_ptr, open_append, resolve_proc, set_window_long_ptr,
    write_handle, write_new_file, read_host_file, create_host_dir, write_host_file_atomic,
    delete_host_file, module_path,
};
