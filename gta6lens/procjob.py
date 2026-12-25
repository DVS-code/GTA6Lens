# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""Tie helper processes (MediaMTX, the capture helper, ffmpeg) to GTA6Lens's
lifetime: they sit in a Windows job that kills them when GTA6Lens exits,
even when it crashes or is ended from Task Manager. A leftover MediaMTX would
otherwise keep its ports and block the live view on the next start."""
from __future__ import annotations

import ctypes
import subprocess
import sys
from ctypes import wintypes

_job = None


def _kill_on_close_job():
    global _job
    if _job is not None or sys.platform != "win32":
        return _job
    k32 = ctypes.WinDLL("kernel32", use_last_error=True)
    k32.CreateJobObjectW.restype = wintypes.HANDLE
    k32.CreateJobObjectW.argtypes = (ctypes.c_void_p, wintypes.LPCWSTR)
    k32.SetInformationJobObject.argtypes = (wintypes.HANDLE, ctypes.c_int,
                                            ctypes.c_void_p, wintypes.DWORD)

    class BASIC(ctypes.Structure):
        _fields_ = [("PerProcessUserTimeLimit", ctypes.c_int64),
                    ("PerJobUserTimeLimit", ctypes.c_int64),
                    ("LimitFlags", wintypes.DWORD),
                    ("MinimumWorkingSetSize", ctypes.c_size_t),
                    ("MaximumWorkingSetSize", ctypes.c_size_t),
                    ("ActiveProcessLimit", wintypes.DWORD),
                    ("Affinity", ctypes.c_size_t),
                    ("PriorityClass", wintypes.DWORD),
                    ("SchedulingClass", wintypes.DWORD)]

    class IO(ctypes.Structure):
        _fields_ = [(n, ctypes.c_uint64) for n in
                    ("Read", "Write", "Other", "ReadT", "WriteT", "OtherT")]

    class EXTENDED(ctypes.Structure):
        _fields_ = [("Basic", BASIC), ("Io", IO),
                    ("ProcessMemoryLimit", ctypes.c_size_t),
                    ("JobMemoryLimit", ctypes.c_size_t),
                    ("PeakProcessMemoryUsed", ctypes.c_size_t),
                    ("PeakJobMemoryUsed", ctypes.c_size_t)]

    job = k32.CreateJobObjectW(None, None)
    if not job:
        return None
    info = EXTENDED()
    info.Basic.LimitFlags = 0x2000             # JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    if not k32.SetInformationJobObject(job, 9, ctypes.byref(info), ctypes.sizeof(info)):
        k32.CloseHandle(job)
        return None
    _job = job                                 # never closed: closing it kills the children
    return _job


def own(proc: subprocess.Popen) -> subprocess.Popen:
    """Put a child process in the kill-on-close job (best effort)."""
    try:
        job = _kill_on_close_job()
        if job:
            k32 = ctypes.WinDLL("kernel32", use_last_error=True)
            k32.AssignProcessToJobObject.argtypes = (wintypes.HANDLE, wintypes.HANDLE)
            k32.AssignProcessToJobObject(job, wintypes.HANDLE(int(proc._handle)))
    except Exception:
        pass
    return proc


def full_speed(proc: subprocess.Popen | None = None) -> bool:
    """Exact timers and no power saving for GTA6Lens (or a child of it), also
    while its window is behind the game. Windows 11 otherwise gives an app
    whose window is covered 15.6 ms timers whatever it asked for, and may run
    it on slow cores: the camera's poses and the live picture then stutter
    just when the game is in front. Best effort."""
    if sys.platform != "win32":
        return False
    try:
        class THROTTLING(ctypes.Structure):
            _fields_ = [("Version", wintypes.ULONG), ("ControlMask", wintypes.ULONG), ("StateMask", wintypes.ULONG)]
        k32 = ctypes.WinDLL("kernel32", use_last_error=True)
        k32.GetCurrentProcess.restype = wintypes.HANDLE
        k32.SetProcessInformation.argtypes = (wintypes.HANDLE, ctypes.c_int, ctypes.c_void_p, wintypes.DWORD)
        k32.SetPriorityClass.argtypes = (wintypes.HANDLE, wintypes.DWORD)
        handle = k32.GetCurrentProcess() if proc is None else wintypes.HANDLE(int(proc._handle))
        if proc is None:
            ctypes.windll.winmm.timeBeginPeriod(1)
        k32.SetPriorityClass(handle, 0x8000)              # above normal: the game is busy on every core
        ok = False
        for what in (1 | 4, 1):                           # EXECUTION_SPEED | IGNORE_TIMER_RESOLUTION; Windows 10: the first
            state = THROTTLING(1, what, 0)
            ok = bool(k32.SetProcessInformation(handle, 4, ctypes.byref(state), ctypes.sizeof(state)))
            if ok:
                break
        return ok
    except Exception:
        return False


def clear_orphaned_mediamtx() -> list[int]:
    """End MediaMTX copies left by a GTA6Lens that is no longer running
    (its parent process is gone). Another app's MediaMTX, or one under a
    running GTA6Lens, is left alone. Returns the ended process ids."""
    if sys.platform != "win32":
        return []
    script = ("Get-CimInstance Win32_Process -Filter \"Name='mediamtx.exe'\" | ForEach-Object {"
              " $p = Get-Process -Id $_.ParentProcessId -ErrorAction SilentlyContinue;"
              " \"$($_.ProcessId)|$($_.ExecutablePath)|$(if ($p) { $p.ProcessName } else { '' })\" }")
    try:
        out = subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-Command", script],
                             capture_output=True, text=True, timeout=20,
                             creationflags=0x08000000).stdout
    except Exception:
        return []
    ended = []
    for line in out.splitlines():
        pid, _, rest = line.strip().partition("|")
        path, _, parent = rest.rpartition("|")
        ours = "\\_internal\\vendor\\mediamtx\\" in path.lower().replace("/", "\\") \
            or "\\gta6lens\\vendor\\mediamtx\\" in path.lower().replace("/", "\\")
        if not pid.isdigit() or not ours or parent:
            continue                           # not ours, or its app is still alive
        subprocess.run(["taskkill", "/pid", pid, "/f"], capture_output=True,
                       timeout=10, creationflags=0x08000000)
        ended.append(int(pid))
    return ended
