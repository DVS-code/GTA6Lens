# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""Recording + a light clip editor (scene splitting) for GTA6Lens.

Standard quality copies the live stream already flowing into MediaMTX
(rtsp://127.0.0.1:8654/gta6) -- already cropped to the phone's view and
encoded on the GPU. High / Max record through their own capture of the
game window: the same slice of the game scaled on the GPU to a recording
size (1080x1920 for High; the game's own resolution, at least that, for
Max) at a much higher bitrate, so the phone's live view stays light. Both
add the PC's sound (WASAPI loopback of the default output, via
PyAudioWPatch) and write a timestamped .mp4 into the Recordings folder.

The editor uses ffmpeg/ffprobe to:
  * list clips + durations,
  * split a clip at given timestamps into scene segments (stream-copy, fast),
  * trim a single in/out range.
"""
from __future__ import annotations

import datetime as _dt
import json
import subprocess
import sys
import threading
import time
from pathlib import Path

from . import config, procjob

# Settings > Recording > Quality for the dedicated capture: (long edge, bps).
# None = the game's own pixels for the slice (never below 1920).
RECORD_SIZES = {"high": (1920, 24_000_000), "max": (None, 50_000_000)}
RECORD_MAX_EDGE = 3840
READY_SECONDS = 6.0


def record_size(crop_w: int, crop_h: int, quality: str) -> tuple[int, int]:
    """The encoded size of a dedicated recording of a crop_w x crop_h slice."""
    long_edge = max(crop_w, crop_h, 2)
    want, _ = RECORD_SIZES[quality]
    if want is None:
        want = max(1920, min(RECORD_MAX_EDGE, long_edge))
    scale = want / long_edge
    return max(2, round(crop_w * scale / 2) * 2), max(2, round(crop_h * scale / 2) * 2)

_NOWIN = 0x08000000 if sys.platform == "win32" else 0


class _LoopbackAudio:
    """Streams the default output device's WASAPI loopback as s16le PCM."""

    def __init__(self):
        self.rate = 48000
        self.channels = 2
        self._pa = None
        self._device = None
        try:
            import pyaudiowpatch as pyaudio
            self._pa = pyaudio.PyAudio()
            self._device = self._pa.get_default_wasapi_loopback()
            self.rate = int(self._device["defaultSampleRate"])
            self.channels = max(1, min(2, int(self._device["maxInputChannels"])))
        except Exception:
            self.close()

    @property
    def available(self) -> bool:
        return self._device is not None

    def pump(self, port: int, stop: threading.Event):
        """Send loopback audio to ffmpeg's TCP input until `stop` is set.
        WASAPI loopback delivers nothing while the PC is silent, so silence
        is filled in to keep the audio clock running with the video."""
        import socket
        import pyaudiowpatch as pyaudio
        sink = None
        while sink is None and not stop.is_set():      # ffmpeg opens RTSP first
            try:
                sink = socket.create_connection(("127.0.0.1", port), timeout=1)
            except OSError:
                stop.wait(0.1)
        if sink is None:
            return
        frames = self.rate // 50                      # 20 ms blocks
        silence = b"\x00" * frames * self.channels * 2
        try:
            stream = self._pa.open(format=pyaudio.paInt16, channels=self.channels,
                                   rate=self.rate, input=True, frames_per_buffer=frames,
                                   input_device_index=self._device["index"])
        except Exception:
            # the sound device went away (unplugged, changed): end the audio
            # input so ffmpeg records the video on its own instead of waiting
            sink.close()
            return
        try:
            while not stop.is_set():
                if stream.get_read_available() >= frames:
                    data = stream.read(frames, exception_on_overflow=False)
                else:
                    stop.wait(0.02)
                    if stream.get_read_available() >= frames:
                        continue
                    data = silence
                sink.sendall(data)
        except Exception:
            pass                                       # ffmpeg or the sound device went away
        finally:
            for done in (stream.stop_stream, stream.close, sink.close):
                try:
                    done()
                except Exception:
                    pass

    def close(self):
        if self._pa is not None:
            try:
                self._pa.terminate()
            except Exception:
                pass
        self._pa = None
        self._device = None


class Recorder:
    def __init__(self):
        self._proc: subprocess.Popen | None = None
        self._audio: _LoopbackAudio | None = None
        self._audio_thread: threading.Thread | None = None
        self._stop_audio = threading.Event()
        self.current_path: Path | None = None
        self.last_error: str | None = None
        self.quality = "standard"              # Settings > Recording > Quality
        self.source = None                     # -> StreamController.recording_source()
        self.on_dedicated_failed = None        # called when that capture can't start
        self.dedicated = False                 # this recording has its own capture
        self.epoch = 0.0                       # time.time() at the file's zero
        self._lock = threading.RLock()         # the phone, the window and the tidy-up

    def is_recording(self) -> bool:
        return self._proc is not None and self._proc.poll() is None

    def start(self, live=True) -> bool:
        """live: the live view stands in when the recording's own capture can't start."""
        with self._lock:
            return self._start(live=live)

    def stop(self) -> Path | None:
        with self._lock:
            return self._stop()

    def set_quality(self, name: str):
        if name in ("standard", "high", "max"):
            self.quality = name

    def _dedicated_input(self):
        """ffmpeg arguments for the recording's own capture of the game
        window (input + video encoder), or None when it can't run."""
        from .streaming import capture_input, centre_crop
        src = self.source() if self.source else None
        if not src:
            return None
        cw, ch = src["client"]
        left, top, right, bottom = centre_crop(cw, ch, src["aspect"])
        ow, oh = record_size(cw - left - right, ch - top - bottom, self.quality)
        fps = int(src["fps"])
        bps = RECORD_SIZES[self.quality][1]
        got = capture_input(src.get("kind", "window"), (src["hwnd"], cw, ch), src["aspect"], (ow, oh), fps)
        if got is None:
            return None
        source, chain, _ = got
        args = ["-init_hw_device", "d3d11va=hl", "-filter_hw_device", "hl",
                "-use_wallclock_as_timestamps", "1", "-f", "lavfi", "-i", source]
        encoder = src.get("encoder")
        gop = str(fps * 2)
        pre = ["-vf", chain] if chain else []
        if encoder == "h264_nvenc":
            video = pre + ["-c:v", "h264_nvenc", "-preset", "p5", "-rc", "cbr", "-b:v", str(bps),
                     "-profile:v", "high", "-g", gop, "-bf", "0"]
        elif encoder == "h264_amf":
            video = pre + ["-c:v", "h264_amf", "-usage", "transcoding", "-quality", "quality",
                     "-rc", "cbr", "-b:v", str(bps), "-g", gop, "-bf", "0"]
        else:
            video = ["-vf", chain or "hwdownload,format=bgra", "-c:v", "libx264", "-preset", "veryfast",
                     "-pix_fmt", "yuv420p", "-b:v", str(min(bps, 20_000_000)), "-g", gop]
        return args, video

    def _start(self, live_only=False, live=True) -> bool:
        """Record with PC audio. Standard copies the live stream (already
        cropped to the phone's view and encoded on the GPU, no second
        encode); High / Max use their own capture at a recording size,
        falling back to the live stream when it can't start."""
        if self.is_recording():
            return True
        self.stop()                            # a recording that ended on its own: tidy up first
        ffmpeg = config.find_ffmpeg()
        if not ffmpeg:
            self.last_error = "ffmpeg not found"
            return False
        ts = _dt.datetime.now().strftime("%Y-%m-%d_%H-%M-%S")
        out = config.recordings_dir() / f"GTA6Lens_{ts}.mp4"
        rtsp = f"rtsp://127.0.0.1:{config.MEDIAMTX_RTSP_PORT}/{config.STREAM_PATH}"
        dedicated = (self._dedicated_input()
                     if self.quality in RECORD_SIZES and not live_only else None)
        if self.quality in RECORD_SIZES and dedicated is None and not live_only \
                and self.on_dedicated_failed:
            self.on_dedicated_failed()         # the live stream carries the quality from now on
        if dedicated is None and not live:
            self.last_error = "The game's window can't be captured."
            return False
        audio = _LoopbackAudio()
        cmd = [ffmpeg, "-hide_banner", "-loglevel", "warning", "-y"]
        if dedicated is not None:
            cmd += dedicated[0]
        else:
            cmd += ["-use_wallclock_as_timestamps", "1", "-rtsp_transport", "tcp", "-i", rtsp]
        audio_port = 0
        if audio.available:
            # Audio arrives on a local TCP input so stdin stays free for 'q'.
            import socket
            with socket.socket() as probe:
                probe.bind(("127.0.0.1", 0))
                audio_port = probe.getsockname()[1]
            cmd += ["-use_wallclock_as_timestamps", "1",
                    "-f", "s16le", "-ar", str(audio.rate),
                    "-ac", str(audio.channels),
                    "-i", f"tcp://127.0.0.1:{audio_port}?listen=1",
                    "-map", "0:v:0", "-map", "1:a:0"]
        else:
            cmd += ["-map", "0:v:0"]
        # Both inputs keep wall-clock timestamps (-copyts) and one shared
        # offset brings them to zero together, so sound stays in sync without
        # touching the copied video.
        self.epoch = time.time()                # the file's zero
        cmd += ["-copyts", "-output_ts_offset", f"-{self.epoch:.6f}"]
        cmd += dedicated[1] if dedicated is not None else ["-c:v", "copy"]
        if audio.available:
            cmd += ["-af", "aresample=async=1000", "-c:a", "aac", "-b:a", "192k"]
        cmd += ["-movflags", "+faststart", str(out)]
        # ffmpeg's log goes to a file: an unread stderr pipe fills up on
        # stream warnings and stalls the encoder.
        self._log = open(config.recordings_dir() / ".last-recording.log", "wb")
        self._log.write((" ".join(cmd) + "\n").encode(errors="replace"))
        self._log.flush()
        self._proc = subprocess.Popen(
            cmd, stdin=subprocess.PIPE,
            stdout=subprocess.DEVNULL, stderr=self._log, creationflags=_NOWIN)
        procjob.own(self._proc)
        self.dedicated = dedicated is not None
        if self.dedicated:
            # a window capture that can't start ends ffmpeg at once: record
            # the live stream instead, for the rest of this game session
            until = time.monotonic() + 1.0
            while time.monotonic() < until and self._proc.poll() is None:
                time.sleep(0.05)
            if self._proc.poll() is not None:
                self._proc = None
                self.dedicated = False
                self._log.close()
                self._log = None
                audio.close()
                if self.on_dedicated_failed:
                    self.on_dedicated_failed()
                if not live:
                    self.last_error = "The game's window can't be captured."
                    return False
                return self._start(live_only=True)
        self.current_path = out
        self.last_error = None if audio.available else "no PC audio device"
        if audio.available:
            self._audio = audio
            self._stop_audio.clear()
            self._audio_thread = threading.Thread(
                target=audio.pump, args=(audio_port, self._stop_audio),
                daemon=True, name="hl-record-audio")
            self._audio_thread.start()
        else:
            audio.close()
        return True

    def _stop(self) -> Path | None:
        """Finish the recording (or tidy up one whose ffmpeg already exited:
        the stream went away). Returns the file if it was written."""
        proc = self._proc
        if proc is None:
            return None
        if proc.poll() is None:
            try:
                # 'q' makes ffmpeg finish both streams and finalize the mp4;
                # the audio sender stops once ffmpeg closes its socket.
                proc.stdin.write(b"q")
                proc.stdin.flush()
                proc.wait(timeout=10)
            except Exception:
                try:
                    proc.terminate(); proc.wait(timeout=3)
                except Exception:
                    proc.kill()
        else:
            self.last_error = f"recording stopped by itself (ffmpeg exit {proc.returncode})"
        try:
            if proc.stdin is not None:
                proc.stdin.close()
        except Exception:
            pass
        self.dedicated = False
        if self._audio is not None:
            self._stop_audio.set()
            if self._audio_thread is not None:
                self._audio_thread.join(timeout=2)
            self._audio.close()
            self._audio = None
        self._audio_thread = None
        if getattr(self, "_log", None) is not None:
            self._log.close()
            self._log = None
        path = self.current_path
        self._proc = None
        return path if path is not None and path.is_file() else None


# ---------------- editor helpers ----------------

def list_recordings() -> list[dict]:
    out = []
    for p in config.recordings_dir().glob("*.mp4"):
        try:
            st = p.stat()
        except OSError:                            # deleted while listing
            continue
        out.append({"path": str(p), "name": p.name, "size_mb": round(st.st_size / 1e6, 1),
                    "duration": probe_duration(p), "_mtime": st.st_mtime})
    out.sort(key=lambda c: c.pop("_mtime"), reverse=True)
    return out


def probe_duration(path: Path) -> float | None:
    ffprobe = config.find_ffprobe()
    if not ffprobe:
        return None
    try:
        r = subprocess.run(
            [ffprobe, "-v", "quiet", "-print_format", "json",
             "-show_format", str(path)],
            capture_output=True, text=True, timeout=15, creationflags=_NOWIN)
        data = json.loads(r.stdout or "{}")
        return float(data.get("format", {}).get("duration", 0.0)) or None
    except Exception:
        return None


def _fmt_ts(seconds: float) -> str:
    seconds = max(0.0, float(seconds))
    h = int(seconds // 3600); m = int((seconds % 3600) // 60)
    s = seconds % 60
    return f"{h:02d}:{m:02d}:{s:06.3f}"


def split_at(path: str, cut_points: list[float]) -> list[str]:
    """Split one clip into scenes at the given cut timestamps (seconds).

    cut_points are interior boundaries; we add 0 and the end automatically.
    Stream-copy, so it's fast and lossless (cuts snap to keyframes).
    Returns the list of written segment paths.
    """
    ffmpeg = config.find_ffmpeg()
    src = Path(path)
    if not ffmpeg or not src.is_file():
        return []
    dur = probe_duration(src) or 0.0
    bounds = [0.0] + sorted(t for t in cut_points if 0 < t < dur) + [dur]
    out_paths = []
    scenes_dir = src.parent / f"{src.stem}_scenes"
    scenes_dir.mkdir(exist_ok=True)
    for i in range(len(bounds) - 1):
        a, b = bounds[i], bounds[i + 1]
        if b - a < 0.05:
            continue
        out = scenes_dir / f"{src.stem}_scene{i+1:02d}.mp4"
        cmd = [
            ffmpeg, "-hide_banner", "-loglevel", "error", "-y",
            "-ss", _fmt_ts(a), "-to", _fmt_ts(b), "-i", str(src),
            "-c", "copy", "-movflags", "+faststart", str(out),
        ]
        try:
            r = subprocess.run(cmd, capture_output=True, creationflags=_NOWIN, timeout=600)
        except subprocess.TimeoutExpired:
            continue                           # a damaged file: skip this scene
        if r.returncode == 0 and out.is_file():
            out_paths.append(str(out))
    return out_paths


def trim(path: str, start: float, end: float) -> str | None:
    """Export a single in/out range as a new clip."""
    ffmpeg = config.find_ffmpeg()
    src = Path(path)
    if not ffmpeg or not src.is_file() or end <= start:
        return None
    out = src.parent / f"{src.stem}_trim_{int(start)}-{int(end)}.mp4"
    cmd = [
        ffmpeg, "-hide_banner", "-loglevel", "error", "-y",
        "-ss", _fmt_ts(start), "-to", _fmt_ts(end), "-i", str(src),
        "-c", "copy", "-movflags", "+faststart", str(out),
    ]
    try:
        r = subprocess.run(cmd, capture_output=True, creationflags=_NOWIN, timeout=600)
    except subprocess.TimeoutExpired:
        return None
    return str(out) if r.returncode == 0 and out.is_file() else None
