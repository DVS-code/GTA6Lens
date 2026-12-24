# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""Makes a video of a scene.

  * VIDEO: plays it once and records the game's window with its sound.
  * SMOOTH: frame by frame. The game's time stands still for every picture,
    so the video is even however fast the PC is (no sound).
  * SPHERE: a 360 video. Frame by frame too: at every moment the camera looks
    six ways, and pano.py lays the six pictures on one sphere. Its sound is
    recorded first, while the scene plays once at its own speed.
"""
from __future__ import annotations

import datetime
import math
import queue
import subprocess
import sys
import threading
import time
from pathlib import Path

import numpy as np

from . import camlink, config, game, gamesound, geom, pano, picture, procjob, recording, scene, streaming

VIDEO, SMOOTH, SPHERE = "video", "smooth", "360"
RATE = 0.25                      # how fast the game runs from one picture to the next
_NOWIN = 0x08000000 if sys.platform == "win32" else 0


class Stopped(Exception):
    pass


def encoder(ffmpeg, width) -> list[str]:
    """The best encoder this PC has, at a quality made for editing. H.264 up
    to 4K; wider pictures are HEVC."""
    gpu, wide = streaming.h264_encoder(ffmpeg), width > 4096
    if gpu == "h264_nvenc":
        out = ["-c:v", "hevc_nvenc" if wide else gpu, "-preset", "p6", "-rc", "vbr", "-cq", "19", "-b:v", "0"]
    elif gpu == "h264_amf":
        out = ["-c:v", "hevc_amf" if wide else gpu, "-quality", "quality", "-rc", "cqp", "-qp_i", "18", "-qp_p", "20"]
    else:
        out = ["-c:v", "libx265" if wide else gpu, "-preset", "fast", "-crf", "18"]
    return out + (["-tag:v", "hvc1"] if wide else [])


COLOURS = ["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv"]
TO_VIDEO = "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p"


class Writer:
    """Frames (BGR, uint8) to an MP4."""

    def __init__(self, ffmpeg, path, width, height, fps, sound=None):
        """sound: (file, where the scene starts in it, how long it is)."""
        extra, maps = [], []
        if sound is not None:
            extra = ["-ss", f"{sound[1]:.3f}", "-t", f"{sound[2]:.3f}", "-i", str(sound[0])]
            maps = ["-map", "0:v:0", "-map", "1:a:0", "-c:a", "aac", "-b:a", "192k"]
        self.log = open(path.with_suffix(".log"), "w+b")
        self.proc = subprocess.Popen(
            [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "bgr24",
             "-s", f"{width}x{height}", "-r", str(fps), "-i", "pipe:0", *extra, *maps, "-vf", TO_VIDEO, *encoder(ffmpeg, width),
             *COLOURS, "-movflags", "+faststart", str(path)],
            stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=self.log, creationflags=_NOWIN)
        procjob.own(self.proc)

    def write(self, frame):
        try:
            self.proc.stdin.write(memoryview(np.ascontiguousarray(frame)).cast("B"))
        except OSError:
            raise RuntimeError(self._why()) from None

    def _why(self):
        self.log.seek(0)
        lines = self.log.read().decode(errors="replace").strip().splitlines()
        return "The video couldn't be written: " + (lines[-1] if lines else "ffmpeg stopped")

    def finish(self):
        self.proc.stdin.close()
        ok = self.proc.wait(timeout=120) == 0
        why = "" if ok else self._why()
        self.close()
        if not ok:
            raise RuntimeError(why)

    def close(self):
        if self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait(timeout=5)
        try:
            self.proc.stdin.close()
        except OSError:
            pass
        name = self.log.name
        self.log.close()
        Path(name).unlink(missing_ok=True)


class Still:
    """Holds the scene at a moment with the game's time standing still, and
    moves it on to the next. Runs in the director's loop (director.hold)."""

    def __init__(self, director, start):
        self.d, self.goal, self.view = director, start, None
        director.playhead = start
        self._cut, self._last = False, None

    def tick(self, link, now):
        dt, self._last = min(0.1, now - (self._last or now)), now
        d = self.d
        going = d.playhead < self.goal - 1e-6
        if going:
            d.playhead = min(self.goal, d.playhead + dt * RATE)
        pose = d.scene.camera(d.playhead, d.places)
        view = self.view
        ride = pose.car if view is None and pose is not None and pose.space == "car" else 0
        d.send_cast(link, True, ride, RATE * d.scene.game_speed(d.playhead) if going else 0.0)
        if view is not None:
            d.driving = bool(link.send_raw("world", *view, cut=self._cut))
            self._cut = False
        elif pose is not None:
            d.send_pose(link, pose)

    def look(self, view):
        """A view from here on (pos, quat, fov in the world), None: the scene's own."""
        with self.d.lock:
            self.view, self._cut = view, True


class Exporter:
    def __init__(self, director):
        self.d = director
        self.make_picture = picture.WindowPicture     # (size, aspect, fps) -> frames; tests bring their own
        self.window = picture.window
        self.make_sound = lambda path: gamesound.GameSound(game.game_pid(), path)
        self.running, self.progress = False, 0.0
        self.message, self.error, self.result = "", "", None
        self.left = None                              # seconds still to go, once known
        self._silent = ""                             # why a video that should have sound has none
        self._cancel = threading.Event()
        self._thread = None

    def start(self, kind=VIDEO, width=3840, fps=30, level=True) -> bool:
        if self.running:
            return False
        self.error, self.result, self.progress, self.left, self._silent = "", None, 0.0, None, ""
        if not self.d.scene.clips:
            self.error = "There is nothing to export yet: add a shot first."
        elif self.d._link() is None:
            self.error = "Start the game and connect to it first."
        elif not config.find_ffmpeg():
            self.error = "ffmpeg is missing."
        if self.error:
            return False
        self.running, self.message = True, "Getting ready…"
        self._cancel.clear()
        self._thread = threading.Thread(target=self._run, args=(kind, width, fps, level), daemon=True, name="g6l-export")
        self._thread.start()
        return True

    def cancel(self):
        self._cancel.set()

    def join(self, timeout=None):
        if self._thread is not None:
            self._thread.join(timeout)

    # ------------------------------------------------------------ helpers
    def _wait(self, seconds):
        if self._cancel.wait(max(0.0, seconds)):
            raise Stopped

    def _until(self, ready, timeout, why=None):
        end = time.monotonic() + timeout
        while not ready():
            if time.monotonic() > end:
                if why:
                    raise RuntimeError(why)
                return False
            self._wait(0.004)
        return True

    def _run(self, kind, width, fps, level):
        d, was = self.d, (self.d.playhead, self.d.loop)
        stamp = datetime.datetime.now().strftime("%Y-%m-%d_%H-%M-%S")
        name = f"{scene.safe_name(d.scene.name)}_{stamp}{'_360' if kind == SPHERE else ''}"
        out = config.recordings_dir() / f"{name}.mp4"
        part = out.with_name(name + ".part.mp4")
        try:
            d.loop, d.even = False, kind == SPHERE
            self._cast_ready()
            (self._video if kind == VIDEO else self._stills)(part, kind, width, fps, level)
            if kind == SPHERE:
                pano.tag_360(part)
            part.replace(out)
            self.result, self.progress, self.message = out, 1.0, f"Saved {out.name}" + self._silent
        except Stopped:
            self.message = "Export stopped."
        except Exception as error:
            self.error = self.message = str(error) or error.__class__.__name__
        finally:
            d.hold, d.even = None, False
            d.loop = was[1]
            d.pause()
            d.seek(was[0])
            part.unlink(missing_ok=True)
            part.with_suffix(".wav").unlink(missing_ok=True)
            self.running = False

    def _cast_ready(self):
        """The first moment is on screen and everybody in it is there."""
        d = self.d
        d.seek(0.0)
        self.message = "Waiting for the cast…"
        wanted = {p.actor.id for p in d.scene.cast(0.0)} if d.in_game else set()

        def there():
            now = d.actors_now
            return all(i in now and now[i].state != camlink.LOADING for i in wanted)
        self._until(there, 30.0)
        self._wait(HUD_FADES if d.clean else 0.6)

    # ------------------------------------------------------------ playing it once
    def _video(self, part, kind, width, fps, level):
        d, ffmpeg, win = self.d, config.find_ffmpeg(), self.window()
        if not win:
            raise RuntimeError("The game's window isn't there.")
        aspect = shape(d.scene.aspect)
        rec = recording.Recorder()
        rec.quality = "max"
        rec.source = lambda: {"hwnd": win[0], "client": tuple(win[1:3]), "aspect": aspect, "fps": fps,
                              "encoder": streaming.h264_encoder(ffmpeg), "kind": "window"}
        rec.on_dedicated_failed = lambda: None
        self.message = "Recording…"
        if not rec.start(live=False):
            raise RuntimeError(rec.last_error or "The recording couldn't start.")
        raw = None
        try:
            self._wait(1.2)
            at = time.time() - rec.epoch
            d.play()
            length = d.scene.duration
            self._until(lambda: (setattr(self, "progress", 0.85 * d.playhead / length), not d.playing)[1], length + 20,
                        "The scene didn't play to its end.")
            self._wait(0.35)
        finally:
            raw = rec.stop()
        if raw is None:
            raise RuntimeError(rec.last_error or "The recording wasn't written.")
        try:
            self.message = "Finishing…"
            finish(ffmpeg, raw, part, at + SCREEN_DELAY, length, d.scene.fades(), self._cancel)
        finally:
            raw.unlink(missing_ok=True)
        if self._cancel.is_set():
            raise Stopped

    def _sound(self, part):
        """Plays the scene once at its own speed and records the game: what
        Writer needs of it, or None (the video is worth having without)."""
        d, length = self.d, self.d.scene.duration
        path = part.with_suffix(".wav")
        sound = self.make_sound(path)
        if not sound.start():
            self._silent = f". It has no sound: Windows couldn't record the game ({sound.error})."
            return None
        try:
            self.message = "Recording the sound…"
            self._wait(0.3)
            at = time.perf_counter()
            d.play()
            self._until(lambda: (setattr(self, "progress", SOUND_PART * d.playhead / length), not d.playing)[1],
                        length + 20, "The scene didn't play to its end.")
            self._wait(0.35)
        finally:
            sound.stop()
        if sound.peak < 30:                           # of 32768
            self._silent = ". It has no sound: the game was silent."
            return None
        self._cast_ready()
        return path, max(0.0, at - sound.epoch + SCREEN_DELAY), length

    # ------------------------------------------------------------ frame by frame
    def _stills(self, part, kind, width, fps, level):
        d, ffmpeg, win = self.d, config.find_ffmpeg(), self.window()
        if not win:
            raise RuntimeError("The game's window isn't there.")
        sphere = kind == SPHERE
        if sphere:
            aspect, width = (1, 1), width // 4 * 4
            height = width // 2
            sharp = width / 360 * 2 * math.tan(math.radians(pano.FACE_FOV / 2)) * 180 / math.pi
            face = int(min(win[2], win[1], sharp)) // 2 * 2
            size = (face, face)
        else:
            aspect = shape(d.scene.aspect)
            l, t, r, b = streaming.centre_crop(win[1], win[2], aspect)
            size = width, height = recording.record_size(win[1] - l - r, win[2] - t - b, "max")
        source = self.make_picture(size, aspect, 60)
        if not source.start():
            raise RuntimeError(source.error or "The game's picture can't be read.")
        frames = max(1, round(d.scene.duration * fps))
        done = SOUND_PART if sphere else 0.0
        jobs, failed = queue.Queue(maxsize=3), []
        stitcher = writer = worker = None
        try:
            sound = self._sound(part) if sphere else None
            if sphere:
                self.message = "Getting ready…"
                stitcher = pano.Stitcher(width, face)
            writer = Writer(ffmpeg, part, width, height, fps, sound)

            def work():
                while (job := jobs.get()) is not None:
                    if failed:
                        continue
                    try:
                        faces, dark = job
                        frame = stitcher.stitch(faces) if sphere else faces[0][:, :, :3]
                        if dark > 0:
                            frame = (frame * (1.0 - dark)).astype(np.uint8)
                        writer.write(frame)
                    except Exception as error:
                        failed.append(error)
            worker = threading.Thread(target=work, daemon=True, name="g6l-export-write")
            worker.start()
            self._until(lambda: source.latest()[0] > 0, 8.0, "The game's window gives no picture.")
            with d.lock:
                still = Still(d, 0.0)
                d.hold = still.tick
            began = time.monotonic()
            for n in range(frames):
                t = min(d.scene.duration, n / fps)
                with d.lock:
                    still.goal, still.view = t, None
                self._until(lambda: d.playhead >= t - 1e-6, 10.0, "The game stopped answering.")
                self._wait(0.05)                      # it stands still, and the app knows where
                base = self._world(t)
                faces = []
                views = pano.face_quats(level_quat(base[1]) if level else base[1]) if sphere else [base[1]]
                for q in views:
                    before = small(source.latest()[1])
                    still.look((base[0], q, pano.FACE_FOV if sphere else base[2]))
                    self._shown(base[0], q)
                    faces.append(self._settled(source, before, 0.35 if sphere else 0.18))
                while True:
                    try:
                        jobs.put((faces, d.scene.darkness(t)), timeout=0.2)
                        break
                    except queue.Full:
                        if self._cancel.is_set():
                            raise Stopped from None
                if failed:
                    raise failed[0]
                self.progress = done + (1.0 - done) * (n + 1) / (frames + 2)
                self.left = (time.monotonic() - began) / (n + 1) * (frames - n - 1)
                self.message = f"Frame {n + 1} of {frames}"
            d.hold = None
            jobs.put(None)
            worker.join()
            worker = None
            if failed:
                raise failed[0]
            self.message = "Finishing…"
            writer.finish()
            writer = None
        finally:
            d.hold = None
            source.close()
            if worker is not None:
                failed.append(Stopped())
                jobs.put(None)
                worker.join(timeout=20)
            if writer is not None:
                writer.close()
            if stitcher is not None:
                stitcher.close()

    def _world(self, t):
        """The scene's camera at t in the world: (pos, quat, fov)."""
        d = self.d
        with d.lock:
            pose = d.scene.camera(t, d.places)
            if pose.space == "car":
                frame = d.places.car(pose.car, t)
                if frame is None:
                    raise RuntimeError("The car the camera rides on is gone.")
                return (*scene.to_world(frame, pose.pos, pose.quat), pose.fov)
            return pose.pos, pose.quat, pose.fov

    def _shown(self, pos, quat):
        """Waits until the game's camera is that view."""
        quat = geom.q_norm(quat)

        def there():
            link = self.d._link()
            got = link.shown_camera() if link else None      # abs(dot) is the cosine of half the angle between them
            return got is not None and math.dist(got[0], pos) < 0.05 and abs(geom.dot(geom.q_norm(got[1]), quat)) > 0.999995
        self._until(there, 8.0, "The game is showing its own camera: close menus and cutscenes, or drive or "
                               "walk a little if you have just loaded in. Then export again.")

    def _settled(self, source, before, patience):
        """The picture once it shows the new view (it was `before`) and has
        stopped changing: anti-aliasing and exposure take a few frames."""
        n = first = source.latest()[0]
        began, last = time.monotonic(), None
        while True:
            if self._cancel.is_set():
                raise Stopped
            got, frame, _ = source.newer(n, 1.0)
            if got == n and not getattr(source, "alive", True):
                raise RuntimeError("The game's picture stopped.")
            n = got
            now = small(frame)
            spent = time.monotonic() - began
            # the capture is a few frames late: what comes first is still the old view
            new = n - first > LATE and (spent > patience or np.abs(now - before).mean() > 2.5)
            still = last is not None and np.abs(now - last).mean() < 1.2
            if new and still or spent > patience + 0.6:
                return frame
            last = now


def small(frame):
    return frame[::24, ::24, :3].astype(np.int16)


SOUND_PART = 0.05                # of the progress bar
HUD_FADES = 2.0                  # s until the minimap and the rest are gone
LATE = 3                         # frames
SCREEN_DELAY = 0.06              # s from the playhead to the captured picture


def shape(aspect: str):
    try:
        w, h = (int(v) for v in aspect.split(":"))
        return (w, h) if w > 0 and h > 0 else (16, 9)
    except ValueError:
        return 16, 9


def level_quat(quat):
    """The same heading with a level horizon."""
    f = geom.q_cols(quat)[1]
    if math.hypot(f[0], f[1]) < 0.05:             # straight up or down: where its top points
        f = geom.q_cols(quat)[2]
    return geom.q_from_angles(0.0, 0.0, geom.heading_of(f))


def finish(ffmpeg, raw, out, start, length, fades, cancel=None):
    """Cuts the scene out of a recording that began earlier, and puts its
    fades through black in."""
    probe = config.find_ffprobe()
    first = 0.0
    if probe:
        got = subprocess.run([probe, "-v", "error", "-show_entries", "format=start_time", "-of", "csv=p=0", str(raw)],
                             capture_output=True, text=True, creationflags=_NOWIN, timeout=15).stdout.strip()
        first = float(got) if got and got != "N/A" else 0.0
    a = max(0.0, start - first)
    v = [f"trim=start={a:.3f}:duration={length:.3f}", "setpts=PTS-STARTPTS"]
    for middle, seconds in fades:
        h = seconds / 2
        v.append(f"fade=t=out:st={middle - h:.3f}:d={h:.3f}:enable='between(t,{middle - h:.3f},{middle:.3f})'")
        v.append(f"fade=t=in:st={middle:.3f}:d={h:.3f}:enable='between(t,{middle:.3f},{middle + h:.3f})'")
    width = 1920
    if probe:
        got = subprocess.run([probe, "-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width", "-of",
                              "csv=p=0", str(raw)], capture_output=True, text=True, creationflags=_NOWIN, timeout=15).stdout
        width = int(got.strip() or width)
    cmd = [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-i", str(raw), "-vf", ",".join(v + ["format=yuv420p"]),
           "-af", f"atrim=start={a:.3f}:duration={length:.3f},asetpts=PTS-STARTPTS", "-map", "0:v:0", "-map", "0:a:0?",
           *encoder(ffmpeg, width), "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart", str(out)]
    if "Audio:" not in subprocess.run([ffmpeg, "-hide_banner", "-i", str(raw)], capture_output=True, text=True,
                                      errors="replace", creationflags=_NOWIN).stderr:
        del cmd[cmd.index("-af"):cmd.index("-af") + 2]
    proc = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
                            creationflags=_NOWIN)
    procjob.own(proc)
    while True:
        try:
            _, err = proc.communicate(timeout=0.3)
            break
        except subprocess.TimeoutExpired:
            if cancel is not None and cancel.is_set():
                proc.kill()
                proc.communicate()
                raise Stopped from None
    if proc.returncode:
        lines = err.decode(errors="replace").strip().splitlines()
        raise RuntimeError("The video couldn't be finished: " + (lines[-1] if lines else "ffmpeg stopped"))
