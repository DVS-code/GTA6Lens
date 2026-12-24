# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""The bundled trainer: VITrainer, loaded into the game by GTA6Lens's own loader.

VITrainer's launcher takes the game's hook for itself, so a camera mod loaded
before it went dead. GTA6Lens's loader puts one mod in front of the other
instead: trainer and camera both run, whichever came first.

The trainer keeps its settings where VITrainer always kept them
(%LOCALAPPDATA%/VITrainer), so a player's own presets are there. Its log goes
into GTA6Lens's data folder; nothing is written into the game folder. A
VITrainer the player started themself is left alone (never two at once).
"""
from __future__ import annotations

import ctypes
import os
import subprocess
import sys
import time
from pathlib import Path

from . import camlink, companion, game

DLL_NAME = "vitrainer.dll"
SETTINGS_NAME = "VITrainer.toml"
PICTURES_NAME = "vitrainer-pictures.exe"
MENU_KEYS = "F4 or RB + D-pad Left"
_QUIET = 0x08000000 | 0x00004000 if sys.platform == "win32" else 0     # no window, below normal priority

# What Z-ROX mods share in the game (third_party/vitrainer/crates/zrox-rt/src/bus.rs)
BUS_ADDRESSES = (0x564950000000, 0x564960000000, 0x564970000000, 0x564980000000)
BUS_MAGIC = int.from_bytes(b"VIPRBUS1", "little")
BUS_VERSION = 1
NAMES = (b"vitrainer", b"zrox-trainer")
FRESH = 5.0                                      # s without a sign of life: not running


class _Slot(ctypes.Structure):
    _fields_ = [("name", ctypes.c_char * 48), ("generation", ctypes.c_uint32), ("_pad", ctypes.c_uint32),
                ("heartbeat_ms", ctypes.c_uint64), ("call", ctypes.c_uint64), ("version", ctypes.c_char * 16)]


class _Bus(ctypes.Structure):
    _fields_ = [("magic", ctypes.c_uint64), ("version", ctypes.c_uint32), ("size", ctypes.c_uint32),
                ("lock", ctypes.c_uint64), ("ready", ctypes.c_uint32), ("_pad", ctypes.c_uint32),
                ("next_seq", ctypes.c_uint64), ("_reserved", ctypes.c_uint64 * 3), ("mods", _Slot * 64)]


# ---- on or off ----
def available() -> bool:
    """This GTA6Lens carries the trainer (a build from the public source doesn't)."""
    return all((companion.companion_dir() / n).is_file() for n in (DLL_NAME, SETTINGS_NAME))


def enabled() -> bool:
    return available() and game.setting("trainer", True) is not False


def set_enabled(on: bool) -> None:
    game.remember(trainer=bool(on))


# ---- in the game ----
def running(pid: int) -> bool:
    """A VITrainer (ours, or one the player started) is alive in this game."""
    try:
        proc = camlink._Proc(pid)
    except OSError:
        return False
    try:
        bus, now = _Bus(), time.perf_counter()
        for at in BUS_ADDRESSES:
            if not proc.read_into(at, bus) or (bus.magic, bus.version, bus.ready) != (BUS_MAGIC, BUS_VERSION, 1):
                continue
            if any(m.generation and m.call and m.name.lower() in NAMES and now - m.heartbeat_ms / 1000 < FRESH
                   for m in bus.mods):
                return True
        return False
    finally:
        proc.close()


def state(pid: int | None) -> str:
    """'missing', 'running', 'waiting' (in the game, not started yet), 'on' or 'off'."""
    if not available():
        return "missing"
    if pid and running(pid):
        return "running"
    if pid and companion.loaded_this_session(pid, "trainer"):
        return "waiting"
    return "on" if enabled() else "off"


def _vitrainer_dir() -> Path:
    return Path(os.environ.get("LOCALAPPDATA") or Path.home()) / "VITrainer"


def _pictures(game_folder: Path) -> tuple[list[str], Path] | None:
    """(command that makes the menu's pictures, their folder), or None."""
    exe = companion.companion_dir() / PICTURES_NAME
    if not exe.is_file():
        return None
    where = [str(game_folder), str(_vitrainer_dir() / "Showroom")]
    try:
        r = subprocess.run([str(exe), "--where", *where], capture_output=True, encoding="utf-8", errors="replace",
                           timeout=20, creationflags=_QUIET)
    except (OSError, subprocess.SubprocessError):
        return None
    kind, _, folder = r.stdout.strip().partition(" ")
    return ([str(exe), *where], Path(folder)) if kind == "OK" and folder else None


def _write_settings(pictures: Path | None) -> Path:
    """The trainer's own settings plus the places it can't find from inside the game."""
    text = (companion.companion_dir() / SETTINGS_NAME).read_text(encoding="utf-8")
    more = f"\n[mod]\nrender_profile = {companion.toml_text(_vitrainer_dir() / 'RenderProfile.ini')}\n"
    if pictures is not None:
        more += f"showroom_cache = {companion.toml_text(pictures)}\n"
    return companion.mod_settings(SETTINGS_NAME, "VITrainer.log", text, more)


def check() -> tuple[bool, str]:
    """Self-test: links the trainer with the game file offline."""
    if not available():
        return True, "not in this build"
    return companion.check_mod(dll=companion.companion_dir() / DLL_NAME, more=(
        "--name", "VITrainer", "--config", str(companion.companion_dir() / SETTINGS_NAME)))


def load(progress=lambda m: None) -> tuple[bool, str]:
    """Put the trainer into the running game, once per game session. The
    camera never depends on it: a failure is only reported."""
    pid = game.game_pid()
    if not pid:
        return False, "GTA VI is not running."
    if companion.loaded_this_session(pid, "trainer") or running(pid):
        return True, ""
    game_file, exe = game.game_file(pid), companion.injector()
    if not game_file or not exe or not available():
        return False, "The trainer's files or the game file are missing."
    progress("Loading the trainer into the game…")
    pictures = _pictures(Path(game_file).parent)
    try:
        settings = _write_settings(pictures and pictures[1])
    except OSError as e:
        return False, f"The trainer couldn't be loaded ({e})."
    kind, message = companion.run_injector(pid, game_file, companion.companion_dir() / DLL_NAME, exe,
                                           "--name", "VITrainer", "--config", str(settings))
    if kind != "OK":
        return False, f"The trainer couldn't be loaded ({message})."
    companion.mark_loaded(pid, "trainer")
    if pictures and not (pictures[1] / "ready.txt").is_file():
        try:                                     # the menu shows them as they get ready
            subprocess.Popen(pictures[0], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                             stderr=subprocess.DEVNULL, creationflags=_QUIET)
        except OSError:
            pass
    return True, ""
