# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""Take the game's camera: put GTA6Lens's camera mod into GTA VI and connect
to it (camlink).

  1. find the game (the runner process holding game_scarlett_master.exe),
  2. if the camera mod isn't there yet, link it into the running game with
     gta6lens-inject.exe (a fork of Z-ROX's injector; nothing on disk
     changes, and the game file is checked against the supported build first),
  3. wait for the mod to start (it starts once the player is in story mode),
  4. connect to its shared block.

GTA6Lens restarted while the game is still running: the mod is still there,
so the link is picked up again without loading anything (reconnect).

The mod stays in the game until the game closes; a second load in the same
game session is never attempted (it would replace the first).
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
import time
from pathlib import Path

from . import camlink, config, game

DLL_NAME = "gta6lens_cam.dll"
INJECTOR_NAME = "gta6lens-inject.exe"
_NOWIN = 0x08000000 if sys.platform == "win32" else 0


def companion_dir() -> Path:
    return config.VENDOR / "companion"


def default_dll_source() -> Path | None:
    p = companion_dir() / DLL_NAME
    return p if p.is_file() else None


def injector() -> Path | None:
    p = companion_dir() / INJECTOR_NAME
    return p if p.is_file() else None


def session_dir() -> Path:
    d = config.data_dir() / "session"
    d.mkdir(parents=True, exist_ok=True)
    return d


def _attach_log(lines):
    try:
        path = config.data_dir() / "attach.log"
        if path.is_file() and path.stat().st_size > 500_000:
            path.replace(path.with_suffix(".old.log"))
        with open(path, "a", encoding="utf-8") as f:
            for line in lines:
                f.write(f"{time.strftime('%Y-%m-%d %H:%M:%S')} {line}\n")
    except OSError:
        pass


def _loaded_file() -> Path:
    return session_dir() / "loaded.json"


def _loaded_pids() -> dict:
    try:
        return json.loads(_loaded_file().read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}


def _key(pid: int, what: str) -> str:
    return str(pid) if what == "camera" else f"{pid}/{what}"


def mark_loaded(pid: int, what: str = "camera"):
    data = {k: v for k, v in _loaded_pids().items() if _pid_alive(int(k.partition("/")[0]))}
    data[_key(pid, what)] = time.time()
    try:
        _loaded_file().write_text(json.dumps(data), encoding="utf-8")
    except OSError:
        pass


def loaded_this_session(pid: int, what: str = "camera") -> bool:
    """This mod (the camera, or the trainer) was put into this game already."""
    return _key(pid, what) in _loaded_pids()


def _pid_alive(pid: int) -> bool:
    import ctypes
    k32 = ctypes.WinDLL("kernel32", use_last_error=True)
    h = k32.OpenProcess(0x1000, False, pid)
    if not h:
        return False
    k32.CloseHandle(h)
    return True


class AttachResult:
    def __init__(self, ok: bool, message: str, link=None, pid: int | None = None):
        self.ok = ok
        self.message = message
        self.link = link
        self.pid = pid


def module_loaded(pid: int) -> bool:
    return camlink.module_present(pid)


def reconnect(pid: int):
    """The camera mod of this game session, if it is running: a CameraLink, or None."""
    if not camlink.module_present(pid):
        return None
    try:
        return camlink.CameraLink(pid)
    except OSError:
        return None


def toml_text(value) -> str:
    return '"' + str(value).replace("\\", "\\\\").replace('"', '\\"') + '"'


def mod_settings(name: str, log: str, text: str = "", more: str = "") -> Path:
    """Writes the settings a mod is loaded with. Its log goes into GTA6Lens's
    data folder: without this, a Z-ROX mod writes one into the game folder."""
    path = session_dir() / name
    path.write_text(f"{text}\n[vitrainer]\nlog_file = false\nlog_path = {toml_text(config.data_dir() / log)}\n{more}",
                    encoding="utf-8")
    return path


def run_injector(pid: int, game_file: Path, dll: Path, exe: Path, *more: str) -> tuple[str, str]:
    """(kind, message): kind is OK, BUSY, NOGAME or ERROR."""
    cmd = [str(exe), "--mod", str(dll), "--game", str(game_file), "--pid", str(pid), *more]
    try:
        r = subprocess.run(cmd, capture_output=True, text=True, timeout=60, creationflags=_NOWIN)
    except (OSError, subprocess.SubprocessError) as e:
        return "ERROR", f"the loader couldn't run ({e})"
    out = (r.stdout or "").strip().splitlines()
    _attach_log([f"pid={pid} loader: {line}" for line in out] + ([f"pid={pid} stderr: {r.stderr.strip()}"]
                                                                   if r.stderr.strip() else []))
    last = out[-1] if out else ""
    kind, _, message = last.partition(" ")
    if kind not in ("OK", "BUSY", "NOGAME", "ERROR"):
        return "ERROR", last or f"the loader stopped (code {r.returncode})"
    return kind, message


def check_mod(game_file: Path | None = None, dll: Path | None = None, more: tuple = ()) -> tuple[bool, str]:
    """Self-test: links the camera mod (or another one: dll) with the game file offline (no game needed)."""
    dll, exe = dll or default_dll_source(), injector()
    game_file = game_file or game.game_file()
    if not dll or not exe:
        return False, "the camera mod or its loader is missing from this GTA6Lens"
    if not game_file:
        return False, "the game folder wasn't found"
    try:
        r = subprocess.run([str(exe), "--check", "--mod", str(dll), "--game", str(game_file), *more],
                           capture_output=True, text=True, timeout=60, creationflags=_NOWIN)
    except (OSError, subprocess.SubprocessError) as e:
        return False, str(e)
    last = ((r.stdout or "").strip().splitlines() or [""])[-1]
    return last.startswith("OK"), last.partition(" ")[2] or last


def attach(dll_source: str | Path | None = None, progress=lambda m: None) -> AttachResult:
    """Load the camera mod if needed and connect to it."""
    pid = game.game_pid()
    if not pid:
        return AttachResult(False, "GTA VI is not running.")

    def stop(message):
        _attach_log([f"pid={pid} ATTACH STOPPED: {message}"])
        return AttachResult(False, message)

    link = reconnect(pid)
    if link is not None:
        _attach_log([f"pid={pid} RECONNECTED to the camera mod at {link.block:#x}"])
        return AttachResult(True, "Camera control: ready.", link=link, pid=pid)

    if not loaded_this_session(pid):
        dll = Path(dll_source) if dll_source else default_dll_source()
        exe = injector()
        if not dll or not dll.is_file() or not exe:
            return stop("The camera mod (gta6lens_cam.dll) or its loader is missing from this GTA6Lens.")
        game_file = game.game_file(pid)
        if not game_file:
            return stop("Couldn't find game_scarlett_master.exe next to the running game.")
        progress("Loading the camera mod into the game…")
        try:
            settings = ["--config", str(mod_settings("camera.toml", "GTA6Lens-mod.log"))]
        except OSError:
            settings = []
        kind, message = run_injector(pid, game_file, dll, exe, *settings)
        if kind == "BUSY":
            return stop("Another Z-ROX mod is in this game session and there is no room beside it. "
                        "Restart the game and try again.")
        if kind == "NOGAME":
            return stop("GTA VI 1.0.2.1 wasn't found in the running game.")
        if kind != "OK":
            return stop(f"Loading the camera mod failed: {message}")
        mark_loaded(pid)

    progress("Waiting for story mode…")
    until = time.monotonic() + 8.0
    while time.monotonic() < until:
        link = reconnect(pid)
        if link is not None:
            _attach_log([f"pid={pid} ATTACHED: camera mod at {link.block:#x}"])
            progress("Camera control: ready.")
            return AttachResult(True, "Camera control: ready.", link=link, pid=pid)
        time.sleep(0.25)
    return stop("The camera mod is in the game and starts once you're in story mode "
                "(not the main menu or a loading screen).")
