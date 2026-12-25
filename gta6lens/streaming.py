# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""Live view: game frames -> H.264 -> MediaMTX (RTSP in, WebRTC/WHEP out).

ffmpeg captures the game WINDOW only (Windows Graphics Capture through
gfxcapture: no desktop, no yellow border), cropped to the phone's screen
shape and scaled on capture, and encodes it on the GPU (NVENC / AMD AMF,
else the CPU). A capture that keeps dying steps down a ladder: GPU frames
straight into the encoder, then NV12 in system memory, then the CPU.

There is deliberately no whole-desktop capture: with no game window there is
nothing to stream and the phone shows "Waiting for GTA VI".
"""
from __future__ import annotations

import math
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

from . import config, game, procjob

_NOWIN = 0x08000000 if sys.platform == "win32" else 0

_MTX_CONFIG = """
logLevel: info
logDestinations: [stdout]
readTimeout: 10s
writeTimeout: 10s
writeQueueSize: 512
udpMaxPayloadSize: 1472

api: yes
apiAddress: 127.0.0.1:{api}

rtsp: yes
rtspTransports: [tcp]
rtspAddress: 127.0.0.1:{rtsp}

rtmp: no
hls: no
srt: no
moq: no

webrtc: yes
webrtcAddress: :{webrtc}
webrtcEncryption: no
webrtcAllowOrigins: ['*']
webrtcLocalUDPAddress: :{webrtc_udp}
webrtcLocalTCPAddress: ''
webrtcIPsFromInterfaces: yes
webrtcAdditionalHosts: [{additional_hosts}]

paths:
  {path}:
    source: publisher
    overridePublisher: yes
"""


def write_mediamtx_config() -> Path:
    # Explicitly advertise our LAN IPs as ICE candidates so a phone on the same
    # Wi-Fi can actually receive the WebRTC media (interface auto-detection can
    # miss or pick the wrong adapter -> black video).
    hosts = config.lan_ipv4s()
    additional = ", ".join(f"'{h}'" for h in hosts) if hosts else ""
    cfg = _MTX_CONFIG.format(
        api=config.MEDIAMTX_API_PORT,
        rtsp=config.MEDIAMTX_RTSP_PORT,
        webrtc=config.MEDIAMTX_WEBRTC_PORT,
        webrtc_udp=config.MEDIAMTX_WEBRTC_UDP,
        additional_hosts=additional,
        path=config.STREAM_PATH,
    )
    # One file per GTA6Lens process: MediaMTX hot-reloads its config when
    # the file changes, so a shared path let one copy (or a test) silently
    # move another copy's running MediaMTX to different ports.
    import os
    work = config.data_dir() / "mediamtx"
    work.mkdir(parents=True, exist_ok=True)
    out = work / f"mediamtx-{os.getpid()}.yml"
    out.write_text(cfg, encoding="utf-8")
    return out


_ENCODER_CACHE: dict[str, str] = {}


def h264_encoder(ffmpeg: str) -> str:
    """The H.264 encoder this PC can actually run: NVIDIA NVENC, then AMD
    AMF, else CPU libx264. The bundled ffmpeg is built with every encoder,
    so each GPU one is proven with a 3-frame test encode, not just listed."""
    if ffmpeg in _ENCODER_CACHE:
        return _ENCODER_CACHE[ffmpeg]
    chosen = "libx264"
    for name in ("h264_nvenc", "h264_amf"):
        try:
            r = subprocess.run(
                [ffmpeg, "-hide_banner", "-loglevel", "error", "-f", "lavfi",
                 "-i", "color=black:s=320x240:r=30", "-frames:v", "3",
                 "-pix_fmt", "yuv420p", "-c:v", name, "-f", "null", "-"],
                capture_output=True, timeout=15, creationflags=_NOWIN)
            if r.returncode == 0:
                chosen = name
                break
        except Exception:
            continue
    _ENCODER_CACHE[ffmpeg] = chosen
    return chosen


def _port_owner(port: int, udp: bool) -> str:
    """Name of the program listening on a local port (netstat), or ''."""
    try:
        out = subprocess.run(["netstat", "-ano", "-p", "UDP" if udp else "TCP"],
                             capture_output=True, text=True, timeout=10,
                             creationflags=_NOWIN).stdout
        for line in out.splitlines():
            parts = line.split()
            if len(parts) >= 4 and parts[1].endswith(f":{port}")                     and (udp or parts[3] == "LISTENING"):
                pid = parts[-1]
                name = subprocess.run(["tasklist", "/fi", f"PID eq {pid}", "/fo", "csv", "/nh"],
                                      capture_output=True, text=True, timeout=10,
                                      creationflags=_NOWIN).stdout.split(",")[0].strip('"')
                return name or f"pid {pid}"
    except Exception:
        pass
    return ""


def busy_ports() -> list[str]:
    """MediaMTX's ports that something else already holds, with the owner."""
    import socket
    checks = [(config.MEDIAMTX_RTSP_PORT, False, "127.0.0.1"),
              (config.MEDIAMTX_WEBRTC_PORT, False, "0.0.0.0"),
              (config.MEDIAMTX_API_PORT, False, "127.0.0.1"),
              (config.MEDIAMTX_WEBRTC_UDP, True, "0.0.0.0")]
    busy = []
    for port, udp, host in checks:
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM if udp else socket.SOCK_STREAM)
        try:
            sock.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
            sock.bind((host, port))
        except OSError:
            owner = _port_owner(port, udp)
            busy.append(f"port {port}/{'udp' if udp else 'tcp'} is in use"
                        + (f" by {owner}" if owner else ""))
        finally:
            sock.close()
    return busy


def mediamtx_log_tail(lines: int = 6) -> str:
    """Last lines of the newest MediaMTX log (one log per GTA6Lens run)."""
    try:
        logs = sorted((config.data_dir() / "mediamtx").glob("mediamtx-*.log"),
                      key=lambda f: f.stat().st_mtime)
        if not logs:
            return ""
        text = logs[-1].read_text(encoding="utf-8", errors="replace")
        return " | ".join(l.strip() for l in text.strip().splitlines()[-lines:])
    except OSError:
        return ""


def reduced_aspect(width: int, height: int) -> tuple[int, int]:
    """Phone viewport -> small integer ratio for --fit-aspect (e.g. 393x852)."""
    width, height = max(1, int(width)), max(1, int(height))
    g = math.gcd(width, height)
    return width // g, height // g


# The phone's Settings > Recording Quality. High / Max record through their
# own capture of the game window (recording.Recorder) at a recording size,
# so the live view to the phone stays light. Only when that capture can't
# run (it failed this session) do recordings copy the live stream, and then
# High / Max raise the live stream's bitrate and NVENC preset instead (p1 is
# the fastest / lowest quality; p3 / p4 look clearly better).
QUALITY = {
    "standard": (12_000_000, "p1"),
    "high": (30_000_000, "p3"),
    "max": (50_000_000, "p4"),
}
CPU_MAX_BPS = 20_000_000           # libx264 ultrafast gains nothing above this

# The phone's decoder budget (long edge, short edge). Many Android phones'
# H.264 decoders show nothing (black) for larger frames, and older ones
# (Android 10) also for Constrained Baseline above 720p: Android gets 720p,
# and one step smaller each time the phone says it can't decode a frame.
DECODE_LONG_EDGE = 1920
DECODE_SHORT_EDGE = 1088
ANDROID_BUDGETS = ((1280, 720), (960, 544), (854, 480))


def decode_budget(width: int, height: int, budget=(DECODE_LONG_EDGE, DECODE_SHORT_EDGE)) -> tuple[int, int]:
    """(w, h) scaled down to fit the decode budget, even, never scaled up."""
    long_edge, short_edge = max(width, height, 2), max(min(width, height), 2)
    scale = min(1.0, budget[0] / long_edge, budget[1] / short_edge)
    return max(2, int(width * scale) & ~1), max(2, int(height * scale) & ~1)


def centre_crop(src_w: int, src_h: int, aspect: tuple[int, int]):
    """(crop_left, crop_top, crop_right, crop_bottom) keeping the centre of a
    src_w x src_h image at `aspect`, sizes rounded to even pixels."""
    aw, ah = aspect
    if src_w * ah > src_h * aw:            # source wider: trim the sides
        w = (src_h * aw // ah) & ~1
        left = ((src_w - w) // 2) & ~1
        return left, 0, src_w - w - left, 0
    h = (src_w * ah // aw) & ~1            # source taller: trim top/bottom
    top = ((src_h - h) // 2) & ~1
    return 0, top, 0, src_h - h - top


def screen_area(hwnd):
    """Where the game's picture is on screen, for screen duplication:
    (DXGI output index, x, y of the client area's top-left on that monitor),
    or None. Outputs are taken in Windows' order with the primary first."""
    try:
        import ctypes
        from ctypes import wintypes
        u = ctypes.windll.user32

        class MONITORINFO(ctypes.Structure):
            _fields_ = [("cbSize", wintypes.DWORD), ("rcMonitor", wintypes.RECT),
                        ("rcWork", wintypes.RECT), ("dwFlags", wintypes.DWORD)]
        monitors = []
        proc = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HMONITOR, wintypes.HDC,
                                  ctypes.POINTER(wintypes.RECT), wintypes.LPARAM)

        def each(hmon, _hdc, _rect, _lp):
            info = MONITORINFO(cbSize=ctypes.sizeof(MONITORINFO))
            if u.GetMonitorInfoW(hmon, ctypes.byref(info)):
                monitors.append((hmon, info.rcMonitor.left, info.rcMonitor.top, bool(info.dwFlags & 1)))
            return True
        u.EnumDisplayMonitors(None, None, proc(each), 0)
        monitors.sort(key=lambda m: not m[3])          # primary first
        u.MonitorFromWindow.restype = wintypes.HMONITOR
        target = u.MonitorFromWindow(wintypes.HWND(hwnd), 2)
        point = wintypes.POINT(0, 0)
        if not u.ClientToScreen(wintypes.HWND(hwnd), ctypes.byref(point)):
            return None
        for index, (hmon, left, top, _) in enumerate(monitors):
            if hmon == target:
                return index, point.x - left, point.y - top
    except Exception:
        pass
    return None


def capture_input(kind, window, aspect, out_size, fps):
    """The capture of the game's slice: (lavfi source, filter chain or None,
    gpu) where gpu says the frames stay on the GPU (no chain needed), or
    None when it can't be set up.

    kind "window": Windows Graphics Capture of the game window (crops and
    scales itself). kind "screen": screen duplication of the game's area of
    its monitor, for a game whose window capture gets no frames (seen with
    a fullscreen game); scaled on the CPU when the size changes."""
    hwnd, client_w, client_h = window
    left, top, right, bottom = centre_crop(client_w, client_h, aspect)
    crop_w, crop_h = client_w - left - right, client_h - top - bottom
    out_w, out_h = out_size
    if kind == "screen":
        area = screen_area(hwnd)
        if area is None:
            return None
        index, x, y = area
        source = (f"ddagrab=output_idx={index}:framerate={fps}:draw_mouse=0"
                  f":video_size={crop_w}x{crop_h}:offset_x={x + left}:offset_y={y + top}")
        if (out_w, out_h) == (crop_w, crop_h):
            return source, None, True
        return source, f"hwdownload,format=bgra,scale={out_w}:{out_h}:flags=bicubic,format=nv12", False
    scale = (f":width={out_w}:height={out_h}:resize_mode=scale:scale_mode=bilinear"
             if (out_w, out_h) != (crop_w, crop_h) else "")
    source = (f"gfxcapture=hwnd={hwnd}:capture_cursor=0:capture_border=0"
              f":display_border=0:max_framerate={fps}"
              f":crop_left={left}:crop_top={top}:crop_right={right}"
              f":crop_bottom={bottom}{scale}:output_fmt=8bit")
    return source, None, True


def game_in_front(hwnd) -> bool:
    try:
        import ctypes
        return ctypes.windll.user32.GetForegroundWindow() == hwnd
    except Exception:
        return False


class StreamController:
    """Runs MediaMTX and supervises the capture (restarts, the phone crop)."""

    WINDOW = "game_window"

    def __init__(self, hold_restarts=lambda: False):
        # True while a recording reads the stream: a restart for a new crop
        # would end that recording, so those wait until it stops.
        self.hold_restarts = hold_restarts
        self._mtx: subprocess.Popen | None = None
        self._procs: list[subprocess.Popen] = []
        self._lock = threading.RLock()
        self._stop = threading.Event()
        self._thread: threading.Thread | None = None
        self._log = None
        self.mode: str | None = None
        self.encoder: str | None = None
        self.orientation: tuple[int, int] = (9, 16)  # portrait live view
        self.wide: tuple[int, int] | None = None     # GAP zoomed out past 0.5x
        self._running_aspect = None
        # Android Chrome's WebRTC often hardware-decodes only Constrained
        # Baseline H.264.
        self.baseline = False
        self.android_step = 0                # index into ANDROID_BUDGETS
        self._running_budget = None
        self._running_baseline = False
        self.quality = "standard"
        self._running_rate = None
        self.dedicated_failed = False      # the recording capture failed this game session
        self._running_pid = None
        # The game window's size the capture was started for: the crop is
        # worked out from it, so a resolution change (e.g. to 3440x1440)
        # needs a restart, or the phone gets a stretched / wrong crop.
        self._running_size = None
        self._new_size = (None, 0)
        self._started_at = 0.0
        self._window_rung = 0
        self.window_rung = None
        # "window" (Windows Graphics Capture) or "screen" (screen duplication,
        # for a game whose window capture gets no frames, this game session)
        self.source_kind = "window"
        self._screen_pid = None
        self._flow = (None, 0.0)            # (bytes MediaMTX has received, since when)
        self._ready = False
        self.last_error: str | None = None

    # ------------------------------------------------------------ MediaMTX
    def start_mediamtx(self) -> bool:
        exe = config.mediamtx_exe()
        if not exe.is_file():
            self.last_error = f"MediaMTX not found at {exe}"
            return False
        busy = busy_ports()
        if busy and any("mediamtx" in b.lower() for b in busy)                 and procjob.clear_orphaned_mediamtx():
            time.sleep(0.5)                    # a crashed GTA6Lens left one behind
            busy = busy_ports()
        if busy:
            self.last_error = "; ".join(busy)
            return False
        # MediaMTX drops its own auto.crt/auto.key in its working folder:
        # keep that in app data, not next to GTA6Lens.exe.
        work = config.data_dir() / "mediamtx"
        work.mkdir(parents=True, exist_ok=True)
        import os
        for stale in (sorted(work.glob("mediamtx-*.log"), key=lambda f: f.stat().st_mtime)[:-5]
                      + [c for c in work.glob("mediamtx-*.yml")
                         if c.stem != f"mediamtx-{os.getpid()}"
                         and time.time() - c.stat().st_mtime > 86400]):
            try:
                stale.unlink()
            except OSError:
                pass                       # a running copy still writes it
        self._mtx_log = open(work / f"mediamtx-{os.getpid()}.log", "wb")
        self._mtx_config = write_mediamtx_config()
        self._mtx = procjob.own(subprocess.Popen(
            [str(exe), str(self._mtx_config)], cwd=str(work),
            stdout=self._mtx_log, stderr=subprocess.STDOUT, creationflags=_NOWIN))
        procjob.full_speed(self._mtx)
        return True

    # ------------------------------------------------------------ lifecycle
    def start(self, ffmpeg: str | None = None) -> bool:
        self.ffmpeg = ffmpeg or config.find_ffmpeg()
        if not self.ffmpeg:
            self.last_error = "ffmpeg not found"
            return False
        if not self.start_mediamtx():
            return False
        time.sleep(0.8)                        # let MediaMTX bind first
        self._stop.clear()
        self._thread = threading.Thread(target=self._supervise, daemon=True,
                                        name="hl-capture")
        self._thread.start()
        return True

    def set_aspect(self, width: int, height: int):
        """The phone's orientation. The live view is a 9:16
        frame in portrait and 16:9 in landscape, cut from the full game
        height; only a rotation changes it (never a browser toolbar)."""
        aspect = (9, 16) if int(height) > int(width) else (16, 9)
        if aspect != self.orientation:
            self.orientation = aspect          # the supervisor restarts capture

    def set_baseline(self, on: bool):
        """An Android phone joined: stream Constrained Baseline H.264 from
        the window path (the supervisor restarts capture on change)."""
        self.baseline = bool(on)

    def set_quality(self, name: str):
        """Recording Quality from the phone (the supervisor restarts capture
        on change, but never during a recording)."""
        if name in QUALITY:
            self.quality = name

    def _live_quality(self) -> str:
        """The quality the LIVE stream uses: standard while recordings have
        their own capture, else the phone's choice (recordings copy it)."""
        if self.quality != "standard" and self.dedicated_failed:
            return self.quality
        return "standard"

    @property
    def bitrate_bps(self) -> int:
        return QUALITY[self._live_quality()][0]

    @property
    def bitrate(self) -> str:
        return f"{self.bitrate_bps // 1_000_000}M"

    @property
    def nvenc_preset(self) -> str:
        return QUALITY[self._live_quality()][1]

    def recording_source(self):
        """What a dedicated recording capture needs (recording.Recorder), or
        None when it can't run: the game window, the slice and the encoder."""
        if self.dedicated_failed:
            return None
        pid = game.game_pid()
        window = game.main_window(pid) if pid else None
        if not window or not getattr(self, "ffmpeg", None):
            return None
        if self._screen_pid == pid and not game_in_front(window[0]):
            return None                        # screen capture only with the game in front
        return {"hwnd": window[0], "client": tuple(window[1:3]), "aspect": self.aspect,
                "fps": config.CAPTURE_FPS, "encoder": h264_encoder(self.ffmpeg),
                "kind": "screen" if self._screen_pid == pid else "window"}

    def set_wide(self, aspect):
        """GAP below 0.5x: send a wider slice of the game picture (3:4 ... the
        full 16:9) than the 9:16 portrait slice -- the camera DLL caps the
        game's own FOV at 120 degrees, so this is how the view gets wider.
        None returns to the normal slice."""
        if aspect is not None:
            w, h = (int(v) for v in aspect)
            if not (0 < w <= 32 and 0 < h <= 32 and 9 * h <= 16 * w):
                return                         # only wider than 9:16, up to 16:9
            aspect = (w, h) if w * 9 <= h * 16 else (16, 9)
        self.wide = aspect

    @property
    def aspect(self) -> tuple[int, int]:
        """The slice actually captured (the supervisor restarts on change)."""
        if self.wide and self.orientation == (9, 16):
            return self.wide
        return self.orientation

    def restart_live(self):
        """Restart the live view's capture now (the "Restart live view"
        buttons): a black or frozen feed usually comes back after this
        without restarting GTA6Lens or the game. The supervisor starts
        the capture again on its next check (within a second)."""
        self.last_error = None
        self._stop_capture()
        self._running_size = None

    def phone_cannot_decode(self):
        """The phone negotiated but never decoded a frame: an Android phone
        gets the next smaller picture (the supervisor restarts the capture)."""
        if self.baseline and self.android_step + 1 < len(ANDROID_BUDGETS):
            self.android_step += 1
            self.last_error = ("phone could not decode the live view; trying "
                               f"{ANDROID_BUDGETS[self.android_step][0]}x"
                               f"{ANDROID_BUDGETS[self.android_step][1]}")

    def budget(self):
        return ANDROID_BUDGETS[self.android_step] if self.baseline else (DECODE_LONG_EDGE, DECODE_SHORT_EDGE)

    def stop(self):
        self._stop.set()
        if self._thread:
            self._thread.join(timeout=3)
        self._stop_capture()
        if self._mtx and self._mtx.poll() is None:
            self._mtx.terminate()
            try:
                self._mtx.wait(timeout=3)
            except Exception:
                self._mtx.kill()
        self._mtx = None
        if getattr(self, "_mtx_log", None):
            self._mtx_log.close()
            self._mtx_log = None
        if getattr(self, "_mtx_config", None):
            try:
                self._mtx_config.unlink()
            except OSError:
                pass
            self._mtx_config = None

    # ------------------------------------------------------------ status
    def mediamtx_alive(self) -> bool:
        return self._mtx is not None and self._mtx.poll() is None

    def capture_alive(self) -> bool:
        with self._lock:
            return bool(self._procs) and all(p.poll() is None for p in self._procs)

    def capture_error(self) -> str | None:
        return self.last_error

    def describe(self) -> str:
        if not self.capture_alive():
            return "waiting for the game window"
        source = "game window" if self.source_kind == "window" else "game screen"
        if self.window_rung == "nv12":
            source += " (NV12)"
        enc = {"h264_nvenc": "NVENC", "h264_amf": "AMD", "libx264": "CPU"}.get(
            self.encoder, self.encoder or "")
        return f"{source} · {enc}"

    def whep_path(self) -> str:
        return f"/{config.STREAM_PATH}/whep"

    # ------------------------------------------------------------ supervisor
    def _supervise(self):
        while not self._stop.is_set():
            try:
                self._tick()
            except Exception as error:
                self.last_error = f"capture supervisor: {error!r}"
            self._stop.wait(1.0)

    MTX_RESTART_SECONDS = 5.0

    def _keep_mediamtx(self) -> bool:
        """MediaMTX carries every phone's video: if it died, start it again
        (at most every 5 s) instead of leaving the live view dead until Stop
        and Start. False while it is down."""
        if self._mtx is None or self._mtx.poll() is None:
            return True
        now = time.monotonic()
        if now - getattr(self, "_mtx_restarted", 0.0) < self.MTX_RESTART_SECONDS:
            return False
        self._mtx_restarted = now
        self.last_error = f"media server stopped (exit {self._mtx.returncode}); restarting it"
        self._stop_capture()
        if getattr(self, "_mtx_log", None):
            self._mtx_log.close()
            self._mtx_log = None
        if not self.start_mediamtx():
            return False
        self._running_size = None              # the capture starts again on the next check
        return False

    def _tick(self):
        if not self._keep_mediamtx():
            return
        pid = game.game_pid()
        window = game.main_window(pid) if pid else None
        alive = self.capture_alive()
        if not pid or not window:
            if self._procs:
                self._stop_capture()
            return
        want = self.WINDOW
        kind = "screen" if self._screen_pid == pid else "window"
        front = game_in_front(window[0])
        if kind == "screen" and not front:
            # screen duplication sees whatever is on screen: only while the game
            # is in front (it doesn't draw behind other windows anyway)
            if self._procs:
                self._stop_capture()
                self._running_size = None
            return
        if alive and self.source_kind == "window" and self._no_frames(front):
            self._screen_pid, kind = pid, "screen"
            self.last_error = "window capture got no frames; using screen capture while the game is in front"
        size = tuple(window[1:3])
        size_ok = True
        if alive and self._running_size is not None and size != self._running_size:
            # resized: restart once the new size holds for two checks (a
            # drag or a mode switch passes through in-between sizes)
            seen, count = self._new_size
            self._new_size = (size, count + 1 if seen == size else 1)
            size_ok = self._new_size[1] < 2
        else:
            self._new_size = (None, 0)
        if alive and self.mode == want and self.source_kind == kind and self._running_aspect == self.aspect \
                and self._running_pid == pid and self._running_baseline == self.baseline \
                and self._running_rate == (self.bitrate_bps, self.nvenc_preset) and size_ok \
                and self._running_budget == self.budget():
            return
        if alive and self._running_pid == pid and self.hold_restarts():
            return                       # recording: keep the current stream for now
        if self._procs and self.mode == self.WINDOW and not alive                 and time.time() - self._started_at < 20:
            self._window_rung += 1             # next rung of the window ladder
        self._stop_capture()
        if pid != self._running_pid:
            self.dedicated_failed = False
            self._window_rung = 0
        self._started_at = time.time()
        # Phones watch this (via /health) to reconnect at once instead of
        # waiting for their WebRTC session to time out on a frozen frame.
        self.generation = getattr(self, "generation", 0) + 1
        self.source_kind = kind
        self._flow = (None, 0.0)
        self._start_window(window)
        self._running_pid = pid
        self._running_size = size
        self._new_size = (None, 0)
        self._running_aspect = self.aspect
        self._running_baseline = self.baseline
        self._running_rate = (self.bitrate_bps, self.nvenc_preset)
        self._running_budget = self.budget()

    NO_FRAMES_SECONDS = 6.0

    def _no_frames(self, front) -> bool:
        """The window capture runs but MediaMTX has received nothing new for
        6 s while the game was in front (it draws nothing when it isn't)."""
        now = time.monotonic()
        if not front:
            self._flow = (None, now)
            return False
        got = self._received()
        if got is None:
            return False
        seen, since = self._flow
        if seen is None or got != seen:
            self._flow = (got, now)
            return False
        return now - since >= self.NO_FRAMES_SECONDS and time.time() - self._started_at >= self.NO_FRAMES_SECONDS

    def _received(self):
        """Bytes MediaMTX has received on the live path (0 when it has no
        publisher yet), or None when its API can't be asked."""
        import json
        import urllib.error
        import urllib.request
        url = f"http://127.0.0.1:{config.MEDIAMTX_API_PORT}/v3/paths/get/{config.STREAM_PATH}"
        try:
            with urllib.request.urlopen(url, timeout=0.5) as r:
                return int(json.loads(r.read().decode()).get("bytesReceived") or 0)
        except urllib.error.HTTPError as error:
            return 0 if error.code == 404 else None
        except Exception:
            return None

    def _rtsp_url(self):
        return f"rtsp://127.0.0.1:{config.MEDIAMTX_RTSP_PORT}/{config.STREAM_PATH}"

    def _open_log(self, name):
        self._log = open(Path(tempfile.gettempdir()) / f"gta6lens_{name}.log", "wb")
        return self._log

    # Window-capture ladder, one rung down each time a rung dies within 20 s
    # in this game session: GPU frames straight into the GPU encoder, then
    # NV12 in system memory into the GPU encoder (AMF's native input is
    # NV12), then the CPU encoder.
    WINDOW_RUNGS = ("gpu", "nv12", "cpu")

    def _start_window(self, window):
        hwnd, client_w, client_h = window
        left, top, right, bottom = centre_crop(client_w, client_h, self.aspect)
        crop_w, crop_h = client_w - left - right, client_h - top - bottom
        out_w, out_h = decode_budget(crop_w, crop_h, self.budget())
        got = capture_input(self.source_kind, window, self.aspect, (out_w, out_h), config.CAPTURE_FPS)
        if got is None:                        # screen area unknown: try the window again
            self.source_kind = "window"
            got = capture_input("window", window, self.aspect, (out_w, out_h), config.CAPTURE_FPS)
        source, chain, _ = got
        encoder = h264_encoder(self.ffmpeg)
        rung = self.WINDOW_RUNGS[min(self._window_rung, 2)]
        if encoder == "libx264":
            rung = "cpu"
        cmd = [self.ffmpeg, "-hide_banner", "-loglevel", "warning",
               "-init_hw_device", "d3d11va=hl", "-filter_hw_device", "hl",
               "-f", "lavfi", "-i", source]
        gop = str(config.CAPTURE_FPS)
        if chain and rung != "cpu":
            cmd += ["-vf", chain]                # already NV12 in system memory
        elif rung == "nv12":
            cmd += ["-vf", "hwdownload,format=bgra,format=nv12"]
        if rung in ("gpu", "nv12") and encoder == "h264_nvenc":
            cmd += ["-c:v", "h264_nvenc", "-preset", self.nvenc_preset, "-tune", "ll",
                    "-profile:v", "baseline" if self.baseline else "main",
                    "-rc", "cbr", "-b:v", self.bitrate,
                    "-g", gop, "-bf", "0"]
        elif rung in ("gpu", "nv12") and encoder == "h264_amf":
            cmd += ["-c:v", "h264_amf", "-usage", "ultralowlatency",
                    "-profile:v", "constrained_baseline" if self.baseline else "main",
                    "-rc", "cbr", "-b:v", self.bitrate, "-g", gop, "-bf", "0",
                    # AMF's periodic keyframes are plain I-frames unless
                    # forced_idr is on, and a WebRTC player only starts on an
                    # IDR with SPS/PPS: force an IDR every second and carry
                    # the headers in-band on each one (Android showed
                    # packets=10k, frames=0 without this).
                    "-force_key_frames", "expr:gte(t,n_forced*1)", "-forced_idr", "1",
                    "-header_spacing", gop, "-bsf:v", "dump_extra=freq=keyframe"]
        else:
            encoder = "libx264"
            cmd += ["-vf", chain or "hwdownload,format=bgra",
                    "-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency",
                    "-profile:v", "baseline", "-pix_fmt", "yuv420p",
                    "-b:v", f"{min(self.bitrate_bps, CPU_MAX_BPS) // 1_000_000}M", "-g", gop]
        cmd += ["-an", "-f", "rtsp", "-rtsp_transport", "tcp", self._rtsp_url()]
        log = self._open_log("capture")
        log.write(f"--- {time.strftime('%H:%M:%S')} {self.source_kind} capture rung={rung} encoder={encoder} "
                  f"baseline={self.baseline} out={out_w}x{out_h}\n".encode())
        log.flush()
        proc = procjob.own(subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                            stderr=log, creationflags=_NOWIN))
        procjob.full_speed(proc)
        with self._lock:
            self._procs = [proc]
            self.mode, self.encoder = self.WINDOW, encoder
            self.window_rung = rung
        self._ready = True

    def request_keyframe(self):
        """A phone joined mid-stream: the window capture already sends a
        keyframe every second, so there is nothing to ask for."""
        return None

    def _stop_capture(self):
        with self._lock:
            procs, self._procs = self._procs, []
        for p in procs:
            if p.poll() is None:
                p.terminate()
        for p in procs:
            try:
                p.wait(timeout=3)
            except Exception:
                p.kill()
        if self._log:
            self._log.close()
            self._log = None
