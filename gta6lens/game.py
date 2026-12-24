# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""GTA VI detection and launch for GTA6Lens.

The game is the Xbox Series game file (game_scarlett_master.exe 1.0.2.1) run
on the PC by a runner: darner, Larp, Larp-More-Better, or another
VIctory-type build. The runner maps the game file into its own process, so
"the game" here is the runner's process (darner.exe, larp.exe), never its
launcher (larp-launcher.exe stays open beside it). The game folder is the
folder darner.exe sits in (game_scarlett_master.exe is next to it). Larp
keeps it in game-dir.txt in its own folder (beside its bin folder),
Larp-More-Better in lmb.toml ([meta] game_dir).

The folder is remembered in GTA6Lens's settings once seen, so Launch game
works before the game has ever been running with GTA6Lens open.
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

GAME_EXE = "game_scarlett_master.exe"
RUNNER_NAMES = ("darner.exe", "victory.exe", "larp.exe", "larp-znver5.exe", "vodka.exe")
RUNNER_HINTS = ("darner", "victory", "larp", "vodka")
LMB_LAUNCHER = "larp-launcher.exe"
LMB_CONFIG = "lmb.toml"
DARNER = "darner"
LMB = "larp-more-better"
_NOWIN = 0x08000000 if sys.platform == "win32" else 0
# Where people usually keep it (checked when nothing is remembered yet).
COMMON_FOLDERS = (Path("C:/Games/GTA6"), Path("D:/Games/GTA6"), Path("C:/Games"), Path("D:/Games"))


def _is_runner(image_name: str) -> bool:
    n = image_name.lower()
    if "launcher" in n or "gta6lens" in n:
        return False
    return n in RUNNER_NAMES or any(h in n for h in RUNNER_HINTS)


def _processes() -> list[tuple[int, str]]:
    """(pid, image name) of every running process (Toolhelp32 snapshot)."""
    if sys.platform != "win32":
        return []
    import ctypes
    import ctypes.wintypes as wt
    k32 = ctypes.WinDLL("kernel32", use_last_error=True)

    class PROCESSENTRY32W(ctypes.Structure):
        _fields_ = [
            ("dwSize", wt.DWORD), ("cntUsage", wt.DWORD),
            ("th32ProcessID", wt.DWORD),
            ("th32DefaultHeapID", ctypes.POINTER(ctypes.c_ulong)),
            ("th32ModuleID", wt.DWORD), ("cntThreads", wt.DWORD),
            ("th32ParentProcessID", wt.DWORD), ("pcPriClassBase", ctypes.c_long),
            ("dwFlags", wt.DWORD), ("szExeFile", ctypes.c_wchar * 260),
        ]
    k32.CreateToolhelp32Snapshot.restype = wt.HANDLE
    k32.CreateToolhelp32Snapshot.argtypes = [wt.DWORD, wt.DWORD]
    snap = k32.CreateToolhelp32Snapshot(0x02, 0)
    if not snap or snap == ctypes.c_void_p(-1).value:
        return []
    out = []
    try:
        pe = PROCESSENTRY32W()
        pe.dwSize = ctypes.sizeof(pe)
        ok = k32.Process32FirstW(snap, ctypes.byref(pe))
        while ok:
            out.append((pe.th32ProcessID, pe.szExeFile))
            ok = k32.Process32NextW(snap, ctypes.byref(pe))
    finally:
        k32.CloseHandle(snap)
    return out


def game_pid() -> int | None:
    """The runner process holding the game (darner first), or None."""
    runners = [(pid, name) for pid, name in _processes() if _is_runner(name)]
    runners.sort(key=lambda r: r[1].lower() != "darner.exe")
    for pid, _ in runners:
        if main_window(pid) is not None or len(runners) == 1:
            return pid
    return runners[0][0] if runners else None


_pid_cache = (0.0, None)


def game_pid_cached(max_age: float = 1.0) -> int | None:
    """game_pid() at most once per `max_age` seconds (a process snapshot
    costs a few ms; 90 Hz loops ask far more often)."""
    global _pid_cache
    import time as _t
    now = _t.monotonic()
    if now - _pid_cache[0] > max_age:
        _pid_cache = (now, game_pid())
    return _pid_cache[1]


def is_running() -> bool:
    return game_pid() is not None


def image_path(pid: int) -> str | None:
    """Full path of a process image (PROCESS_QUERY_LIMITED_INFORMATION)."""
    if sys.platform != "win32":
        return None
    import ctypes
    import ctypes.wintypes as wt
    k32 = ctypes.WinDLL("kernel32", use_last_error=True)
    k32.OpenProcess.restype = wt.HANDLE
    k32.OpenProcess.argtypes = [wt.DWORD, wt.BOOL, wt.DWORD]
    h = k32.OpenProcess(0x1000, False, pid)
    if not h:
        return None
    try:
        buf = ctypes.create_unicode_buffer(32768)
        size = wt.DWORD(len(buf))
        if k32.QueryFullProcessImageNameW(h, 0, buf, ctypes.byref(size)):
            return buf.value
        return None
    finally:
        k32.CloseHandle(h)


# ---- the game folder ----

def _settings_file() -> Path:
    from . import config
    return config.data_dir() / "game.json"


def _remembered() -> Path | None:
    try:
        folder = Path(json.loads(_settings_file().read_text(encoding="utf-8"))["folder"])
    except (OSError, ValueError, KeyError, TypeError):
        return None
    return folder if (folder / GAME_EXE).is_file() else None


def _settings() -> dict:
    try:
        doc = json.loads(_settings_file().read_text(encoding="utf-8"))
        return doc if isinstance(doc, dict) else {}
    except (OSError, ValueError):
        return {}


def _remember(**what) -> None:
    doc = _settings()
    if all(doc.get(k) == v for k, v in what.items()):
        return
    try:
        path = _settings_file()
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps({**doc, **what}), encoding="utf-8")
    except OSError:
        pass


def setting(name: str, default=None):
    """One of GTA6Lens's remembered settings (game.json)."""
    return _settings().get(name, default)


def remember(**what) -> None:
    _remember(**what)


def remember_folder(folder: Path) -> None:
    _remember(folder=str(folder))


def lmb_game_folder(root: Path) -> Path | None:
    """The game folder a Larp-More-Better folder is set to (lmb.toml), or None."""
    import tomllib
    try:
        with open(root / LMB_CONFIG, "rb") as f:
            folder = Path(tomllib.load(f)["meta"]["game_dir"])
    except (OSError, ValueError, KeyError, TypeError):
        return None
    return folder if (folder / GAME_EXE).is_file() else None


def _folder_of_running(pid: int | None = None) -> Path | None:
    pid = pid or game_pid()
    path = image_path(pid) if pid else None
    if not path:
        return None
    if (Path(path).parent / GAME_EXE).is_file():
        return Path(path).parent
    # Larp-More-Better: <LMB>\bin\larp.exe, and <LMB>\lmb.toml
    root = Path(path).parent.parent
    folder = lmb_game_folder(root)
    if folder is not None:
        if (root / LMB_LAUNCHER).is_file():
            _remember(launcher=str(root / LMB_LAUNCHER))
        return folder
    # Larp: <Larp>\bin\larp.exe, and <Larp>\game-dir.txt names the game folder
    for cfg in (Path(path).parent / "game-dir.txt", Path(path).parent.parent / "game-dir.txt"):
        try:
            folder = Path(cfg.read_text(encoding="utf-8-sig").strip())
        except OSError:
            continue
        if (folder / GAME_EXE).is_file():
            return folder
    return None


def _search_common() -> Path | None:
    for root in COMMON_FOLDERS:
        try:
            if (root / GAME_EXE).is_file():
                return root
            for child in sorted(root.iterdir()) if root.is_dir() else []:
                if (child / GAME_EXE).is_file():
                    return child
        except OSError:
            continue
    return None


def lmb_launcher() -> Path | None:
    """Larp-More-Better's launcher: the one last played with, else one in a
    usual place that is set up for a game."""
    try:
        exe = Path(_settings()["launcher"])
        if exe.is_file() and lmb_game_folder(exe.parent):
            return exe
    except (KeyError, TypeError):
        pass
    for base in COMMON_FOLDERS:
        try:
            for exe in sorted(base.glob("*/" + LMB_LAUNCHER), reverse=True):
                if lmb_game_folder(exe.parent):
                    return exe
        except OSError:
            continue
    return None


def _from_lmb() -> Path | None:
    exe = lmb_launcher()
    return lmb_game_folder(exe.parent) if exe else None


def game_folder(pid: int | None = None) -> Path | None:
    """The folder with game_scarlett_master.exe: the running game's, else the
    remembered one, else a usual place."""
    running = _folder_of_running(pid)
    if running is not None:
        if running != _remembered():
            remember_folder(running)
        return running
    return _remembered() or _search_common() or _from_lmb()


def game_file(pid: int | None = None) -> Path | None:
    folder = game_folder(pid)
    return folder / GAME_EXE if folder else None


def runner_exe(folder: Path | None = None) -> Path | None:
    folder = folder or game_folder()
    if not folder:
        return None
    for name in RUNNER_NAMES:
        if (folder / name).is_file():
            return folder / name
    return None


def find_install() -> Path | None:
    return game_folder()


def is_installed() -> bool:
    return game_folder() is not None


def installed_editions() -> list[str]:
    return ([LMB] if lmb_launcher() else []) + ([DARNER] if runner_exe() else [])


def running_edition() -> str | None:
    return DARNER if game_pid() else None


def identify_running(pid: int | None = None) -> dict:
    pid = pid or game_pid()
    if not pid:
        return {}
    path = image_path(pid)
    return {"edition": DARNER, "path": path, "folder": str(_folder_of_running(pid) or "")}


# ---- launch ----

def launch(edition: str | None = None) -> bool:
    """Start the game: with Larp-More-Better when it is set up (its launcher
    plays at once with its own settings), else through the runner in the
    game folder (darner opens its own menu: pick the profile there). True if
    a launch was issued."""
    if is_running():
        return True
    lmb, darner = lmb_launcher(), runner_exe()
    if edition == DARNER and darner:
        lmb = None
    if lmb:
        cmd = [str(lmb), "--play"]
    elif darner:
        cmd = [str(darner)]
    else:
        return False
    try:
        subprocess.Popen(cmd, cwd=str(Path(cmd[0]).parent), creationflags=0x00000008)  # DETACHED_PROCESS
        return True
    except OSError:
        return False


# ---- window ----

def main_window(pid: int | None = None):
    """(hwnd, client_width, client_height) of the game's largest visible
    top-level window, or None."""
    pid = pid or game_pid_cached()
    if not pid or sys.platform != "win32":
        return None
    import ctypes
    import ctypes.wintypes as wt
    user32 = ctypes.WinDLL("user32", use_last_error=True)
    best = []

    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def visit(hwnd, _):
        owner = wt.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value == pid and user32.IsWindowVisible(hwnd) \
                and not user32.IsIconic(hwnd):
            if user32.GetWindowLongW(hwnd, -20) & 0x80:          # WS_EX_TOOLWINDOW
                return True
            cls = ctypes.create_unicode_buffer(64)
            user32.GetClassNameW(hwnd, cls, 64)
            if cls.value == "ConsoleWindowClass":                # darner's console
                return True
            rect = wt.RECT()
            if user32.GetClientRect(hwnd, ctypes.byref(rect)):
                w, h = rect.right - rect.left, rect.bottom - rect.top
                if w >= 320 and h >= 240:
                    titled = user32.GetWindowTextLengthW(hwnd) > 0
                    best.append((titled, w * h, hwnd, w, h))
        return True

    user32.EnumWindows(visit, 0)
    if not best:
        return None
    _, _, hwnd, w, h = max(best)
    return hwnd, w, h


def window_title() -> str | None:
    """The exact title of the game's main window (for gdigrab), or None."""
    got = main_window(game_pid())
    if not got or sys.platform != "win32":
        return None
    import ctypes
    user32 = ctypes.WinDLL("user32", use_last_error=True)
    n = user32.GetWindowTextLengthW(got[0])
    if n <= 0:
        return None
    buf = ctypes.create_unicode_buffer(n + 1)
    user32.GetWindowTextW(got[0], buf, n + 1)
    return buf.value or None


def fullscreen() -> bool:
    """darner draws in a window (borderless when it fills the screen)."""
    return False


def status() -> dict:
    pid = game_pid()
    folder = game_folder(pid)
    return {
        "installed": folder is not None,
        "install_path": str(folder) if folder else None,
        "editions": installed_editions(),
        "running": pid is not None,
        "pid": pid,
        "edition": DARNER if pid else None,
    }
