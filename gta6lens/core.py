# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""GTA6Lens orchestrator: ties the camera link, web server and stream
together, and runs the asyncio loop on a background thread so the Qt UI stays
responsive.
"""
from __future__ import annotations

import asyncio
import sys
import threading
import time

from . import camlink, carpose, config, streaming, server, recording, game, companion, director, export, trainer


class CameraSwitcher:
    """GTA6Lens draws its own script camera, so there is no game camera to
    pick: this only watches the session and hands the screen back to the
    game's camera as soon as the last phone leaves (the mod would also do it
    on its own once the poses stop, about a second later)."""

    def __init__(self, orch: "Orchestrator"):
        self._orch = orch
        self.desired: str | None = None
        self.state = "idle"
        self._had_clients = False
        self._thread: threading.Thread | None = None
        self._stop = threading.Event()

    def set_target(self, label: str | None):
        self.desired = label

    def start(self):
        if self._thread and self._thread.is_alive():
            if not self._stop.is_set():
                return
            self._thread.join(timeout=1.0)
        self._stop.clear()
        self._thread = threading.Thread(target=self._run, daemon=True, name="g6l-session")
        self._thread.start()

    def stop(self):
        self._stop.set()

    def snapshot(self) -> dict:
        return {"desired": self.desired, "observed": "gta6lens" if self.state == "matched" else None,
                "observedKind": None, "observedIndex": None, "attempts": 0, "state": self.state}

    def _run(self):
        while not self._stop.is_set():
            try:
                self._tick()
            except Exception:
                pass
            self._stop.wait(0.3)

    def _tick(self):
        srv, link = self._orch.server, self._orch.link
        clients = len(getattr(srv, "_clients", ())) if srv is not None else 0
        if clients:
            self._had_clients = True
            st = link.status() if link is not None else None
            self.state = "matched" if st and st.get("active_camera") == "gta6lens" else "switching"
            return
        self.state = "idle"
        self.desired = None
        if self._had_clients:
            self._had_clients = False
            if link is not None:
                try:
                    link.restore_camera()
                except Exception:
                    pass


def _server_start_problem(error) -> str:
    """What to tell the user when the phone page's server can't start."""
    if isinstance(error, OSError) and getattr(error, "winerror", None) in (10048, 10013):
        return (f"Port {config.WEB_PORT} is in use by another program (or another "
                "GTA6Lens). Close it and press Start again.")
    return f"The phone page couldn't start ({error}). Press Stop, then Start."


class Orchestrator:
    def _set_quality(self, name):
        """Settings > Recording > Quality: the recorder's own capture size,
        and the live stream's bitrate when recordings have to copy it."""
        self.recorder.set_quality(name)
        self.stream.set_quality(name)

    def __init__(self):
        self.link: camlink.CameraLink | None = None
        self.companion_pid: int | None = None
        self.trainer_error = ""
        self.recorder = recording.Recorder()
        self.stream = streaming.StreamController(
            # a recording that copies the live stream holds it steady; one
            # with its own capture (High / Max) doesn't need to
            hold_restarts=lambda: self.recorder.is_recording() and not self.recorder.dedicated)
        self.recorder.source = self.stream.recording_source
        self.recorder.on_dedicated_failed = lambda: setattr(self.stream, "dedicated_failed", True)
        # The player's vehicle, from the camera mod's block.
        self.car = carpose.CarTracker(lambda: self.link)
        # The Synthesizer (it drives the camera instead of the phone while it plays).
        self.director = director.Director(lambda: self.link)
        self.exporter = export.Exporter(self.director)
        self.server: server.HorizonServer | None = None
        self._loop: asyncio.AbstractEventLoop | None = None
        self._thread: threading.Thread | None = None
        self._runner = None
        self.lan_ip = config.primary_lan_ip()
        self.running = False
        self.switcher = CameraSwitcher(self)
        self._attach_lock = threading.Lock()   # auto-attach vs the Take camera button
        self._life_lock = threading.RLock()    # Start / Stop from the window or the tray
        self._record_lock = threading.Lock()

    # ---- camera module ----
    def refresh_companion(self) -> bool:
        # An attach in progress owns the link (and holds this lock while the
        # mod loads): report what we have instead of waiting.
        if not self._attach_lock.acquire(blocking=False):
            return self.link is not None
        try:
            return self._refresh_companion()
        finally:
            self._attach_lock.release()

    def _drop_link(self):
        if self.link is not None:
            try:
                self.link.close()
            except Exception:
                pass
        self.link = None
        self.companion_pid = None
        if self.server:
            self.server.link = None

    def _set_link(self, link, pid: int):
        if self.link is not None and self.link is not link:
            try:
                self.link.close()
            except Exception:
                pass
        self.link = link
        self.companion_pid = pid
        if self.server:
            self.server.link = link

    def _refresh_companion(self) -> bool:
        """Keep the link to this game's camera module current: drop it when
        the game closed or restarted, or the module lost the camera (the
        desktop app then takes it again); pick the module up again when
        GTA6Lens restarted while the game kept running."""
        gpid = game.game_pid()
        if self.link is not None and (gpid is None or self.companion_pid != gpid
                                      or self.link.lost or not self.link.module_alive(3.0)):
            self._drop_link()
        if gpid is None:
            return False
        if self.link is not None:
            return True
        link = companion.reconnect(gpid)
        if link is not None:
            self._set_link(link, gpid)
            return True
        return False

    # ---- taking the camera ----
    def attach_companion(self, progress=lambda m: None) -> tuple[bool, str]:
        with self._attach_lock:
            if trainer.enabled():
                self._load_trainer(progress)
            if self._refresh_companion():
                return True, "Camera control: ready."
            res = companion.attach(progress=progress)
            if res.ok and res.link is not None:
                self._set_link(res.link, res.pid)
            return res.ok, res.message

    # ---- the trainer ----
    def _load_trainer(self, progress=lambda m: None):
        try:
            ok, message = trainer.load(progress)
        except Exception as error:               # never in the camera's way
            ok, message = False, f"The trainer couldn't be loaded ({error})."
        self.trainer_error = "" if ok else message

    def set_trainer(self, on: bool):
        """Switch the bundled trainer on (into a running game at once) or off
        (from the next game start: a mod stays in the game until it closes)."""
        trainer.set_enabled(on)
        self.trainer_error = ""
        if on and game.game_pid():
            with self._attach_lock:
                self._load_trainer()

    def trainer_status(self, pid: int | None) -> dict:
        return {"state": trainer.state(pid), "enabled": trainer.enabled(), "error": self.trainer_error}

    # ---- game ----
    def game_status(self) -> dict:
        return game.status()

    def launch_game(self, edition: str | None = None) -> bool:
        return game.launch(edition)

    # ---- lifecycle ----
    def start(self, start_capture: bool = True) -> dict:
        """Start everything (any thread; a second call while running is a
        no-op). Returns a status dict."""
        with self._life_lock:
            if self.running:
                return self.status()
            return self._start(start_capture)

    def _start(self, start_capture):
        self.lan_ip = config.primary_lan_ip()   # may have changed since the app opened
        self.server_error = None
        self.refresh_companion()
        # A fresh server (and pairing code) every start: don't let the wait
        # below see the previous session's server and show its old code.
        self.server = None
        if start_capture:
            self.stream.start()
        self._thread = threading.Thread(target=self._run_loop, daemon=True)
        self._thread.start()
        self.switcher.start()
        # wait briefly for the server to bind (or to fail)
        for _ in range(60):
            if self.server_error or (self.server is not None and self._runner is not None):
                break
            time.sleep(0.05)
        self.running = True
        return self.status()

    def _run_loop(self):
        # The selector loop, not Windows' default proactor: when handling a
        # new connection raises anything but a network error, the proactor
        # never takes the next one, so the server went deaf with its socket
        # still open ("Can't reach GTA6Lens" on the phone, found live
        # 2026-10-29). The selector loop handles each connection on its own.
        # This loop runs no subprocesses, the one thing it can't do.
        self._loop = (asyncio.SelectorEventLoop() if sys.platform == "win32"
                      else asyncio.new_event_loop())
        asyncio.set_event_loop(self._loop)

        def log_loop_error(loop, context):
            error = context.get("exception")
            server.server_log(f"event loop: {context.get('message')} {error!r}")
            loop.default_exception_handler(context)
        self._loop.set_exception_handler(log_loop_error)
        self.server = server.HorizonServer(
            self.link, (self.lan_ip, config.MEDIAMTX_WEBRTC_PORT)
        )
        self.server.record_toggle = self.toggle_recording
        self.server.director = self.director
        self.server.viewport_hook = self.stream.set_aspect
        self.server.wide_hook = self.stream.set_wide
        self.server.keyframe_hook = self.stream.request_keyframe
        self.server.livefail_hook = self.stream.phone_cannot_decode
        self.server.baseline_hook = self.stream.set_baseline
        self.server.quality_hook = self._set_quality
        self.server.restart_hook = self.stream.restart_live
        self.server.stream_generation = lambda: getattr(self.stream, "generation", 0)
        self.server.switcher = self.switcher
        self.server.speed_source = lambda: self.car.speed(max_age=0.05)
        self.server.recording_state = self.recorder.is_recording
        try:
            self._runner = self._loop.run_until_complete(
                self.server.run(host="0.0.0.0", port=config.WEB_PORT))
        except Exception as error:
            self.server_error = _server_start_problem(error)
            server.server_log(f"web server could not start: {error!r}")
            self.server = None
            self._loop.close()
            return
        try:
            self._loop.run_forever()
        finally:
            try:
                self._loop.close()
            except Exception:
                pass

    # ---- recording ----
    def toggle_recording(self) -> bool:
        """Start/stop recording the live stream (already cropped to the
        phone's view at the source) with PC audio. The phone and the window
        can both press it: one at a time."""
        with self._record_lock:
            return self._toggle_recording()

    def _toggle_recording(self) -> bool:
        if self.recorder.is_recording():
            self.recorder.stop()
            return False
        if not self.stream.capture_alive():
            self.recorder.stop()               # tidy a recording that ended on its own
            self.recorder.last_error = "no live view to record yet"
            return False
        self.recorder.start()
        return self.recorder.is_recording()

    def stop(self):
        with self._life_lock:
            self._stop()

    def _stop(self):
        self.running = False
        self.switcher.stop()
        if self.recorder.is_recording():
            self.recorder.stop()
        self.stream.stop()
        if self._loop and self._loop.is_running():
            async def _shutdown():
                try:
                    if self._runner:
                        await self._runner.cleanup()
                except Exception:
                    pass
                self._loop.stop()
            self._loop.call_soon_threadsafe(
                lambda: self._loop.create_task(_shutdown()))
        if self._thread:
            self._thread.join(timeout=3)
        self.server = None
        self._runner = None
        if self.link:
            try:
                # hand the camera (and its zoom) back to the game; the module
                # stays loaded and the next Start picks it up again
                self.link.send_pose(None)
            except Exception:
                pass
            self._drop_link()

    # ---- info for UI ----
    def client_url(self) -> str:
        return f"https://{self.lan_ip}:{config.WEB_PORT}/"

    def pair_code(self) -> str:
        return self.server.pair_code if self.server else "--------"

    def status(self) -> dict:
        return {
            "lan_ip": self.lan_ip,
            "url": self.client_url(),
            "pair_code": self.pair_code(),
            "companion": self.link is not None,
            "companion_pid": self.companion_pid,
            "mediamtx": self.stream.mediamtx_alive(),
            "capture": self.stream.capture_alive(),
            "capture_mode": self.stream.describe(),
            "capture_error": self.stream.capture_error(),
            "clients": len(self.server._clients) if self.server else 0,
            "server_error": getattr(self, "server_error", None),
            "tls_error": getattr(self.server, "tls_error", None) if self.server else None,
            "module": self.server.module_state() if self.server else None,
            "camera_wait": self.server.camera_wait() if self.server else None,
        }
