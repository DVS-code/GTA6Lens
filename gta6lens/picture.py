# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""The game window's picture as plain frames: the Synthesizer's preview, and
the views a 360 video is made of. Its own small capture (ffmpeg, the game's
window only, also while another window covers it); the phone's live view and
the recordings don't change."""
from __future__ import annotations

import subprocess
import sys
import threading
import time

import numpy as np

from . import config, game, procjob, streaming

_NOWIN = 0x08000000 if sys.platform == "win32" else 0


def window():
    """(hwnd, width, height) of the game's window, or None."""
    pid = game.game_pid()
    return game.main_window(pid) if pid else None


class WindowPicture:
    """latest() is the newest frame: (its number, height x width x 4 BGRA, when it came)."""

    def __init__(self, size, aspect=(16, 9), fps=30):
        self.size = tuple(max(2, int(v) // 2 * 2) for v in size)
        self.aspect, self.fps = aspect, fps
        self.error = ""
        self._proc = None
        self._new = threading.Condition()
        self._frame = (0, None, 0.0)
        self.on_frame = None              # called on the reading thread for each new picture

    def start(self) -> bool:
        ffmpeg, win = config.find_ffmpeg(), window()
        if not ffmpeg or not win:
            self.error = "The game's window isn't there." if ffmpeg else "ffmpeg is missing."
            return False
        source, _, _ = streaming.capture_input("window", win, self.aspect, self.size, self.fps)
        cmd = [ffmpeg, "-hide_banner", "-loglevel", "error", "-init_hw_device", "d3d11va=hl",
               "-filter_hw_device", "hl", "-f", "lavfi", "-i", source, "-vf", "hwdownload,format=bgra",
               "-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "bgra", "pipe:1"]
        self._proc = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                      stderr=subprocess.DEVNULL, creationflags=_NOWIN)
        procjob.full_speed(procjob.own(self._proc))
        threading.Thread(target=self._read, args=(self._proc,), daemon=True, name="g6l-picture").start()
        return True

    def _read(self, proc):
        w, h = self.size
        while True:
            frame = np.empty((h, w, 4), np.uint8)
            view, got = memoryview(frame).cast("B"), 0
            while got < len(view):
                n = proc.stdout.readinto(view[got:])
                if not n:
                    with self._new:
                        self._new.notify_all()
                    return
                got += n
            with self._new:
                self._frame = (self._frame[0] + 1, frame, time.perf_counter())
                self._new.notify_all()
            if self.on_frame is not None:
                self.on_frame()

    @property
    def alive(self) -> bool:
        return self._proc is not None and self._proc.poll() is None

    def latest(self):
        with self._new:
            return self._frame

    def newer(self, than: int, timeout: float):
        """The first frame after number `than`, or the newest one when none comes in time."""
        with self._new:
            self._new.wait_for(lambda: self._frame[0] > than, timeout)
            return self._frame

    def close(self):
        proc, self._proc = self._proc, None
        if proc is not None:
            proc.kill()
            proc.wait(timeout=3)
            proc.stdout.close()
