# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""GTA6Lens LAN web server.

Serves the phone page (web/) and a pose WebSocket. The phone streams one
message per frame; the send loop turns the latest one into a camera shot
(rig.Rig) about 90 times a second and hands it to the camera mod (camlink).

Endpoints:
  GET  /                      -> phone page
  GET  /config.json           -> runtime config for the page (WHEP url, etc.)
  GET  /health                -> status JSON
  GET  /pair?code=XXXX        -> check a pairing code, get a session token
  WS   /pose                  -> phone messages in (rig.read_message)
  POST /whep                  -> WHEP proxy to MediaMTX (same origin for HTTPS)
  POST /record                -> start / stop recording on the PC
  POST /viewport              -> phone screen size (live view crop)
  GET  /recordings            -> recordings saved on the PC
  GET  /recordings/{name}     -> download one recording
"""
from __future__ import annotations

import asyncio
import collections
import json
import math
import secrets
import threading
import time

from aiohttp import web, WSMsgType

from . import __version__, config, rig, tls


def _game_label() -> str:
    """The game, for the phone's settings."""
    return "Grand Theft Auto VI"


def server_log(line: str):
    """Append a line to server.log in the data folder (kept small); the
    self-test shows its end. For web server trouble the user can't see."""
    try:
        path = config.data_dir() / "server.log"
        if path.is_file() and path.stat().st_size > 200_000:
            path.write_text("", encoding="utf-8")
        with path.open("a", encoding="utf-8") as f:
            f.write(f"{time.strftime('%Y-%m-%d %H:%M:%S')} {line}\n")
    except OSError:
        pass


class HorizonServer:
    SEND_HZ = 90.0              # camera shots a second
    STALE_HOLD_SECONDS = 0.9    # the camera holds this long when the phone goes quiet

    def __init__(self, link, stream_whep_host_port):
        self.link = link                     # may be None until companion found
        self.stream_whep_host_port = stream_whep_host_port  # (host, port) for WHEP
        self.pair_code = self._make_code()
        # Session tokens handed out by /pair. Everything except the page, its
        # static files and /pair needs one: without it any device on the
        # Wi-Fi could drive the camera or download recordings.
        self._tokens: dict[str, float] = {}       # token -> issued, least recently used first
        self.app = web.Application(middlewares=[self._require_pairing])
        # The pose send loop ends with the server (Stop in the desktop app),
        # so a Stop -> Start never leaves two loops talking to the game.
        self._stopped = threading.Event()

        async def _on_cleanup(app):
            self._stopped.set()
        self.app.on_cleanup.append(_on_cleanup)
        self._clients = set()
        self._setup_routes()
        # --- the phone's latest message (written by the socket, read by the send loop) ---
        self._lock = threading.Lock()
        self._sample = None
        self._last_rx = 0.0
        # --- camera state, owned by the send loop ---
        self.rig = rig.Rig(rig.car_views_path())
        self._active_before = False
        self._vehicle = None           # {"dims", "seat_across"} from the camera mod
        self._motion = None            # (at, speed m/s, felt acceleration) from the camera mod
        self.camera_target = None      # "gta6lens" while the phone drives the camera

    OPEN_PATHS = ("/", "/config.json", "/pair")

    @web.middleware
    async def _require_pairing(self, request, handler):
        path = request.path
        if path in self.OPEN_PATHS or path.startswith("/static/"):
            return await handler(request)
        token = request.headers.get("X-HL-Token") or request.query.get("t", "")
        if token and token in self._tokens:
            self._tokens[token] = self._tokens.pop(token)   # most recently used last
            return await handler(request)
        return web.json_response({"ok": False, "error": "not paired"}, status=401)

    @staticmethod
    def _make_code() -> str:
        # 8 chars, Crockford-ish, easy to type
        alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"
        return "".join(secrets.choice(alphabet) for _ in range(8))

    def _setup_routes(self):
        self.app.router.add_get("/", self.handle_index)
        self.app.router.add_get("/config.json", self.handle_config)
        self.app.router.add_get("/health", self.handle_health)
        self.app.router.add_get("/pair", self.handle_pair)
        self.app.router.add_get("/pose", self.handle_pose_ws)
        self.app.router.add_post("/whep", self.handle_whep)
        self.app.router.add_post("/record", self.handle_record)
        self.app.router.add_post("/viewport", self.handle_viewport)
        self.app.router.add_post("/livefail", self.handle_livefail)
        self.app.router.add_post("/phonelog", self.handle_phonelog)
        self.app.router.add_get("/recordings", self.handle_recordings)
        self.app.router.add_get("/recordings/{name}", self.handle_recording_file)
        self.app.router.add_static("/static/", str(config.WEB_DIR), show_index=False)

    async def handle_index(self, request):
        index = config.WEB_DIR / "index.html"
        if not index.is_file():
            return web.Response(text="client not built", status=500)
        return web.FileResponse(index)

    async def handle_config(self, request):
        self._note_phone(request)              # pick the stream profile before the first WHEP
        tls_on = getattr(self, "_tls_on", False)
        ws_scheme = "wss" if tls_on else "ws"
        import hashlib
        import platform
        pc_name = platform.node() or "This PC"
        # A short id for the phone's settings, the same every time on this PC.
        hub_id = hashlib.sha256(pc_name.encode("utf-8")).hexdigest()[:16]
        return web.json_response({
            # Same-origin relative WHEP: the page is HTTPS, a direct http://
            # fetch to MediaMTX would be blocked as mixed content.
            "whepUrl": "/whep",
            "poseWs": f"{ws_scheme}://{request.host}/pose",
            "pairRequired": True,
            "pcName": pc_name,
            "hubId": hub_id,
            "game": _game_label(),
            "version": __version__,
        })

    def _note_phone(self, request):
        """Android Chrome often decodes only Constrained Baseline H.264 over
        WebRTC: tell the capture side which kind of phone is watching."""
        hook = getattr(self, "baseline_hook", None)
        if hook:
            hook("android" in request.headers.get("User-Agent", "").lower())

    def phone_log(self, line: str):
        """Append to the phone log the self-test reports (kept small)."""
        try:
            path = config.data_dir() / "phone.log"
            if path.is_file() and path.stat().st_size > 200_000:
                path.replace(path.with_suffix(".old.log"))
            with open(path, "a", encoding="utf-8") as f:
                f.write(f"{time.strftime('%H:%M:%S')} {line[:600]}\n")
        except OSError:
            pass

    async def handle_phonelog(self, request):
        """What the phone's player saw (codec, frames decoded, errors)."""
        try:
            body = await request.json()
        except Exception:
            return web.json_response({"ok": False}, status=400)
        ua = request.headers.get("User-Agent", "")
        try:
            text = json.dumps(body)[:500]
        except (TypeError, ValueError):
            text = "(unreadable)"
        self.phone_log(f"[phone] {text} | {ua[:120]}")
        return web.json_response({"ok": True})

    async def handle_whep(self, request):
        """Proxy WHEP to MediaMTX over loopback (see handle_config note)."""
        from aiohttp import ClientSession, ClientTimeout
        body = await request.read()
        self._note_phone(request)
        hook = getattr(self, "keyframe_hook", None)
        if hook:
            hook()                             # the new phone gets a picture at once
        _, whep_port = self.stream_whep_host_port
        url = f"http://127.0.0.1:{whep_port}/{config.STREAM_PATH}/whep"
        offered = sorted({l.split(" ", 1)[1].strip() for l in body.decode(errors="replace").splitlines()
                          if l.startswith("a=rtpmap:") and " " in l})
        try:
            async with ClientSession(timeout=ClientTimeout(total=8)) as s:
                async with s.post(url, data=body,
                                  headers={"Content-Type": "application/sdp"}) as r:
                    text = await r.text()
                    if r.status >= 300:
                        self.phone_log(f"[whep] {r.status} {text.strip()[:200]} | "
                                       f"phone offers {', '.join(offered)[:300]}")
                    else:
                        fmtp = [l for l in text.splitlines() if l.startswith("a=fmtp:")]
                        self.phone_log(f"[whep] {r.status} answer {' ; '.join(fmtp)[:250]}")
                    return web.Response(text=text, status=r.status,
                                        content_type="application/sdp")
        except Exception as error:
            self.phone_log(f"[whep] proxy failed: {error!r}")
            return web.Response(text="", status=502)

    async def handle_health(self, request):
        with self._lock:
            sample = dict(self._sample) if self._sample else None
            last_rx = self._last_rx
        return web.json_response({
            "ok": True,
            "companionLinked": self.link is not None,
            "switcher": (self.switcher.snapshot()
                         if getattr(self, "switcher", None) else None),
            "clients": len(self._clients),
            "lastPoseAgeMs": int((time.time() - last_rx) * 1000)
                             if last_rx else None,
            "lastSample": sample,
            "pipelineActive": self._active_before,
            "camera": self.rig.info(),
            "gap": self.rig.gap_info if self._active_before else None,
            "cameraTarget": self.camera_target,
            "recording": (bool(self.recording_state())
                          if getattr(self, "recording_state", None) else None),
            "streamGen": (self.stream_generation()
                          if getattr(self, "stream_generation", None) else None),
            "cameraModule": self.module_state(),
            "cameraWait": self.camera_wait(),
            # the phone shows its Key button once the Synthesizer is in use
            "synth": bool(getattr(getattr(self, "director", None), "armed", False)),
        })

    # Why the camera mod holds back while the phone is driving (camlink.REASONS),
    # in words for the phone and the PC. "poses too old" is a passing hiccup.
    WAIT_TEXT = {"not in story mode (menu or loading)": "load into story mode",
                 "a cutscene is playing": "a cutscene is playing",
                 "not in a vehicle": "get in a vehicle for Car View",
                 "the game has no free camera": "the game's camera is busy",
                 "a mission camera is on screen": "a mission or the game has the camera (just loaded in? drive or walk a little)"}

    def camera_wait(self) -> str | None:
        """What the camera mod is waiting for while the phone drives, or None."""
        if not self._active_before:
            return None
        st = self.fresh_status(max_age=1.5)
        if not st or st.get("mod_state") != 2:
            return None
        return self.WAIT_TEXT.get(st.get("mod_reason"))

    def module_state(self) -> str:
        """The camera module inside the game: "off" (not loaded / not linked),
        "ok" (answering), "no response" (linked but silent for 3 s -- the
        phone and live view can look fine while the camera isn't moved)."""
        if self.link is None:
            return "off"
        return "ok" if self.fresh_status(max_age=3.0) is not None else "no response"

    async def handle_record(self, request):
        """Toggle the desktop app's clean game recording (no phone UI in it).
        The orchestrator wires record_toggle after constructing the server."""
        cb = getattr(self, "record_toggle", None)
        if cb is None:
            return web.json_response(
                {"ok": False, "error": "recording unavailable"}, status=503)
        state_fn = getattr(self, "recording_state", None)
        was = bool(state_fn()) if state_fn else False
        loop = asyncio.get_running_loop()
        try:
            # stopping waits for ffmpeg to finish the file: keep it off the loop
            state = bool(await loop.run_in_executor(None, cb))
        except Exception:
            return web.json_response({"ok": False}, status=500)
        if not was and not state:              # asked to start, but it couldn't
            return web.json_response({"ok": False, "error": "recording unavailable"}, status=503)
        return web.json_response({"ok": True, "recording": state})

    async def handle_viewport(self, request):
        """The phone's screen size: the live view is cropped to it at the
        source, so the stream and recordings show exactly the phone's view."""
        try:
            body = await request.json()
        except Exception:
            return web.json_response({"ok": False}, status=400)
        if not isinstance(body, dict):
            return web.json_response({"ok": False}, status=400)
        if body.get("restart") is True:        # "Restart live view"
            hook = getattr(self, "restart_hook", None)
            if hook is None:
                return web.json_response({"ok": False}, status=503)
            hook()
            return web.json_response({"ok": True})
        if "quality" in body:                  # Settings > Recording Quality
            hook = getattr(self, "quality_hook", None)
            if hook is None or body.get("quality") not in ("standard", "high", "max"):
                return web.json_response({"ok": False}, status=400)
            hook(body["quality"])
            return web.json_response({"ok": True})
        if "wide" in body:                     # GAP zoomed out past 0.5x
            wide_hook = getattr(self, "wide_hook", None)
            wide = body.get("wide")
            if wide_hook is None or not (wide is None or (
                    isinstance(wide, list) and len(wide) == 2
                    and all(isinstance(v, int) for v in wide))):
                return web.json_response({"ok": False}, status=400)
            wide_hook(tuple(wide) if wide else None)
            return web.json_response({"ok": True})
        try:
            w, h = int(body.get("width", 0)), int(body.get("height", 0))
        except (TypeError, ValueError):
            return web.json_response({"ok": False}, status=400)
        hook = getattr(self, "viewport_hook", None)
        if hook is None or not (100 <= w <= 10000 and 100 <= h <= 10000):
            return web.json_response({"ok": False}, status=400)
        hook(w, h)
        return web.json_response({"ok": True})

    async def handle_livefail(self, request):
        """The phone's player got no picture: switch capture paths."""
        hook = getattr(self, "livefail_hook", None)
        self.phone_log("[livefail] no picture after 8 s; trying the other capture path")
        if hook:
            hook()
        return web.json_response({"ok": True})

    async def handle_recordings(self, request):
        items = []
        for p in config.recordings_dir().glob("*.mp4"):
            try:
                st = p.stat()
            except OSError:                        # deleted while listing
                continue
            items.append({"name": p.name, "sizeMb": round(st.st_size / 1e6, 1),
                          "modified": int(st.st_mtime)})
        items.sort(key=lambda i: i["modified"], reverse=True)
        return web.json_response({"ok": True, "recordings": items})

    async def handle_recording_file(self, request):
        name = request.match_info.get("name", "")
        folder = config.recordings_dir().resolve()
        path = (folder / name).resolve()
        if path.parent != folder or path.suffix.lower() != ".mp4" \
                or not path.is_file():
            raise web.HTTPNotFound()
        return web.FileResponse(path, headers={
            "Content-Disposition": f'attachment; filename="{path.name}"'})

    async def handle_pair(self, request):
        code = (request.query.get("code") or "").strip().upper().replace("-", "")
        ok = secrets.compare_digest(code, self.pair_code)
        token = secrets.token_urlsafe(18) if ok else ""
        if token:
            while len(self._tokens) >= 64:         # forget the longest-unused ones
                self._tokens.pop(next(iter(self._tokens)))
            self._tokens[token] = time.time()
        return web.json_response({"ok": ok, "token": token})

    async def handle_pose_ws(self, request):
        ws = web.WebSocketResponse(heartbeat=20)
        await ws.prepare(request)
        self._clients.add(ws)
        try:
            async for msg in ws:
                if msg.type == WSMsgType.TEXT:
                    try:
                        data = json.loads(msg.data)
                    except (ValueError, TypeError):
                        continue
                    if isinstance(data, dict):
                        try:
                            self._ingest(data)
                        except Exception as error:      # never drop the phone over one sample
                            server_log(f"pose sample ignored: {error!r}")
                elif msg.type == WSMsgType.ERROR:
                    break
        finally:
            self._clients.discard(ws)
        return ws

    def _ingest(self, data: dict):
        sample = rig.read_message(data)
        with self._lock:
            self._sample = sample
            self._last_rx = time.time()
        ev = sample.get("ev")
        if ev is not None and ev[0] != getattr(self, "_last_ev", None):
            first = getattr(self, "_last_ev", None) is None
            self._last_ev = ev[0]
            director = getattr(self, "director", None)
            # the phone's Key button: the camera on screen becomes a Synthesizer key
            if ev[1] == "key" and not first and director is not None:
                try:
                    director.key()
                except Exception:
                    pass

    # ------------------------------------------------------------------
    # Send loop: 90 shots a second
    # ------------------------------------------------------------------
    def _send_loop(self):
        # Windows sleeps in 15.6 ms steps unless asked for 1 ms timers: the
        # loop then ran at 64 shots a second instead of 90
        try:
            import ctypes
            ctypes.windll.winmm.timeBeginPeriod(1)
        except Exception:
            pass
        next_at = time.perf_counter()
        while True:
            next_at += 1.0 / self.SEND_HZ
            wait = next_at - time.perf_counter()
            if wait < -0.05:
                next_at = time.perf_counter()        # fell behind: don't burst to catch up
                wait = 0.0
            if self._stopped.wait(max(0.0, wait)):
                break
            try:
                self._send_tick()
            except Exception as error:  # keep the loop alive
                print(f"GTA6Lens camera tick failed: {error!r}")

    STATUS_SECONDS = 1.0 / 6          # the car's seat, size and motion

    def _status_loop(self):
        """Ask the camera mod for its status ~6 times a second on its own
        thread, so a slow answer never stalls the 90 Hz shots. The camera
        watcher reads the same reply (fresh_status) instead of asking again."""
        while not self._stopped.wait(self.STATUS_SECONDS):
            link = self.link
            if link is None:
                continue
            try:
                st = link.status(timeout=0.3)
            except Exception:
                st = None
            if st:
                self._status = (time.monotonic(), st)
                try:
                    self._ingest_status(st)
                except Exception:
                    pass

    def fresh_status(self, max_age=0.5):
        """The camera mod's last status reply if it's recent, else None."""
        got = getattr(self, "_status", None)
        if got and time.monotonic() - got[0] <= max_age:
            return got[1]
        return None

    def _ingest_status(self, st):
        across = st.get("seat_across")
        if not (isinstance(across, (int, float)) and math.isfinite(across) and 0.3 <= abs(across) <= 1.5):
            across = None
        dims = st.get("vehicle_dims")
        self._vehicle = {"seat_across": across, "dims": tuple(dims) if rig._dims_ok(dims) else None}
        speed, accel = st.get("speed_mps"), st.get("accel")
        if isinstance(speed, (int, float)) and isinstance(accel, (list, tuple)) and len(accel) == 3:
            self._motion = (time.time(), float(speed), tuple(float(a) for a in accel))

    def _send_tick(self):
        now = time.time()
        director = getattr(self, "director", None)
        if director is not None and director.driving:
            # the Synthesizer shows its camera: the phone waits
            if self._active_before:
                self.rig.pause()
                self._active_before = False
            self.camera_target = "gta6lens"
            return
        with self._lock:
            sample = self._sample
            last_rx = self._last_rx
        quiet = now - last_rx
        phone_active = (sample is not None and bool(self._clients) and sample["live"]
                        and quiet <= self.STALE_HOLD_SECONDS)
        active = phone_active and self.link is not None
        self.camera_target = "gta6lens" if phone_active else None
        if not active:
            if self._active_before:
                # the game gets its camera back, once
                if self.link is not None:
                    try:
                        self.link.send_pose(None)
                    except Exception:
                        pass
                self.rig.pause()
                self._active_before = False
            return
        self._active_before = True
        motion = self._motion if self._motion and now - self._motion[0] <= 0.5 else None
        shot = self.rig.step(sample, now, fresh=quiet <= rig.STICK_HOLD_SECONDS,
                             vehicle=self._vehicle, speed=self.speed_mps(),
                             accel=motion[2] if motion else None)
        try:
            self.link.send_pose(shot)
        except Exception:
            pass

    def speed_mps(self):
        """The car's speed: from the orchestrator's speed_source, else the
        camera mod's own reading if it is fresh."""
        source = getattr(self, "speed_source", None)
        if source is not None:
            try:
                v = source()
            except Exception:
                v = None
            if v is not None:
                return v
        m = self._motion
        if m and time.time() - m[0] <= 1.0:
            return abs(m[1])
        return None

    WATCHDOG_SECONDS = 15.0
    WATCHDOG_TIMEOUT = 3.0        # a healthy server answers in milliseconds

    def _listen_watchdog(self, loop, port):
        """Every 15 s, check that the web server still answers (a TLS
        handshake to itself on 127.0.0.1). Its socket can stay open while it
        stops accepting -- the phone then sees "Can't reach GTA6Lens" until
        the app restarts -- so after two failed checks in a row the listener
        is opened again, and that is written to server.log."""
        import socket
        import ssl as _ssl
        ctx = _ssl.create_default_context()
        ctx.check_hostname = False
        ctx.verify_mode = _ssl.CERT_NONE
        fails = 0
        while not self._stopped.wait(self.WATCHDOG_SECONDS):
            if not loop.is_running():
                return
            try:
                with socket.create_connection(("127.0.0.1", port), timeout=self.WATCHDOG_TIMEOUT) as raw:
                    if self._tls_on:
                        raw.settimeout(self.WATCHDOG_TIMEOUT)
                        with ctx.wrap_socket(raw, server_hostname="gta6lens"):
                            pass
                fails = 0
            except OSError as error:
                fails += 1
                server_log(f"self-check failed ({fails}): {error!r}")
            if fails >= 2:
                fails = 0
                server_log("web server stopped accepting: opening it again")
                try:
                    asyncio.run_coroutine_threadsafe(self._reopen_site(), loop).result(timeout=15)
                    server_log("web server reopened")
                except Exception as error:
                    server_log(f"reopening failed: {error!r}")

    async def _reopen_site(self):
        runner, host, port, ssl_ctx = self._site_args
        try:
            await self._site.stop()
        except Exception:
            pass
        self._site = web.TCPSite(runner, host, port, ssl_context=ssl_ctx)
        await self._site.start()

    async def _close_clients(self, app):
        for ws in list(self._clients):
            try:
                await ws.close(code=1001, message=b"GTA6Lens stopped")
            except Exception:
                pass

    async def run(self, host: str = "0.0.0.0", port: int | None = None):
        port = port or config.WEB_PORT
        # Stop must free the port at once: aiohttp otherwise waits up to 60 s
        # for open connections (the phone's websocket, keep-alive requests),
        # and a quick Stop -> Start found port 8787 still taken.
        self.app.on_shutdown.append(self._close_clients)
        runner = web.AppRunner(self.app, shutdown_timeout=1.0)
        await runner.setup()
        ssl_ctx = None
        self.tls_error = None
        try:
            import ssl as _ssl
            cert_p, key_p = tls.ensure_cert()
            ssl_ctx = _ssl.SSLContext(_ssl.PROTOCOL_TLS_SERVER)
            try:
                ssl_ctx.load_cert_chain(str(cert_p), str(key_p))
            except Exception:
                # a damaged certificate: make a new one and try once more
                for f in (cert_p, key_p):
                    try:
                        f.unlink()
                    except OSError:
                        pass
                cert_p, key_p = tls.ensure_cert()
                ssl_ctx.load_cert_chain(str(cert_p), str(key_p))
        except Exception as error:
            ssl_ctx = None
            self.tls_error = f"{type(error).__name__}: {error}"
            server_log(f"HTTPS certificate failed: {error!r}")
        self._tls_on = ssl_ctx is not None
        site = web.TCPSite(runner, host, port, ssl_context=ssl_ctx)
        for attempt in range(12):
            try:
                await site.start()
                break
            except OSError as error:
                # the previous session's socket can take a moment to close
                if getattr(error, "winerror", None) not in (10048, 10013) or attempt == 11:
                    await runner.cleanup()
                    raise
                await asyncio.sleep(0.5)
        self._site_args = (runner, host, port, ssl_ctx)
        self._site = site
        threading.Thread(target=self._status_loop, daemon=True,
                         name="g6l-status").start()
        threading.Thread(target=self._listen_watchdog, args=(asyncio.get_running_loop(), port),
                         daemon=True, name="g6l-watchdog").start()
        threading.Thread(target=self._send_loop, daemon=True,
                         name="g6l-shots").start()
        return runner
