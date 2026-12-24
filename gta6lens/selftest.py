# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""`GTA6Lens.exe --self-test`: check every piece GTA6Lens needs on this
PC and write GTA6Lens-selftest.txt next to the exe, for testers to send
back. Read-only towards the game; starts nothing it doesn't stop again."""
from __future__ import annotations

import asyncio
import json
import platform
import ssl
import subprocess
import sys
import time
import traceback

from . import __version__, config, game, streaming


def _check(results, name, fn):
    try:
        ok, detail = fn()
    except Exception as error:
        ok, detail = False, f"{type(error).__name__}: {error}"
    results.append((ok, name, detail))


def _game():
    folder = game.game_folder()
    pid = game.game_pid()
    where = str(folder) if folder else "game folder not found"
    if not pid:
        return folder is not None, f"{where}; not running"
    from . import camlink
    mod = "camera mod running" if camlink.module_present(pid) else "camera mod not loaded yet"
    return True, f"{where}; running (pid {pid}); {mod}"


def _camera_mod():
    """Links the camera mod with the game file offline: proves the mod fits
    this exact game build without touching the game."""
    from . import companion
    return companion.check_mod()


def _trainer():
    from . import trainer
    return trainer.check()


def _web_server():
    from . import server

    async def probe():
        srv = server.HorizonServer(None, ("127.0.0.1", config.MEDIAMTX_WEBRTC_PORT))
        runner = await srv.run(host="127.0.0.1", port=18787)
        try:
            import aiohttp
            ctx = ssl.create_default_context()
            ctx.check_hostname = False
            ctx.verify_mode = ssl.CERT_NONE
            scheme = "https" if srv._tls_on else "http"
            async with aiohttp.ClientSession(connector=aiohttp.TCPConnector(ssl=ctx)) as s:
                base = f"{scheme}://127.0.0.1:18787"
                async with s.get(f"{base}/health") as r:
                    locked = r.status == 401          # unpaired devices are refused
                async with s.get(f"{base}/pair", params={"code": srv.pair_code}) as r:
                    token = (await r.json()).get("token", "")
                async with s.get(f"{base}/health", headers={"X-HL-Token": token}) as r:
                    body = await r.json()
                if not locked:
                    return False, "the web server answered an unpaired device" 
            return body.get("ok") is True and srv._tls_on, \
                f"{scheme.upper()} ok" if srv._tls_on else "HTTPS certificate failed (phones need HTTPS)"
        finally:
            await runner.cleanup()
    return asyncio.run(probe())


def _gta6lens_running() -> bool:
    """Another GTA6Lens (the app itself) is running next to this test."""
    import os
    out = subprocess.run(["tasklist", "/fi", "IMAGENAME eq GTA6Lens.exe", "/fo", "csv", "/nh"],
                         capture_output=True, text=True, timeout=10,
                         creationflags=0x08000000).stdout
    pids = [int(line.split(",")[1].strip('"')) for line in out.splitlines()
            if line.lower().startswith('"gta6lens.exe"')]
    return any(pid != os.getpid() for pid in pids)


def _media_server():
    if _gta6lens_running():
        # The open app holds the media server's ports once Start is pressed.
        busy = streaming.busy_ports()
        if busy and all("mediamtx.exe" in b for b in busy):
            return True, "in use by the running GTA6Lens (that's fine)"
        if busy:
            return False, "; ".join(busy)
        # open but not started: the ports are free, so test it ourselves below
    sc = streaming.StreamController()
    try:
        if not sc.start_mediamtx():
            return False, sc.last_error or "MediaMTX did not start"
        time.sleep(2.0)
        if sc.mediamtx_alive():
            return True, f"running (ports {config.MEDIAMTX_WEBRTC_PORT}, {config.MEDIAMTX_WEBRTC_UDP}/udp)"
        return False, "exited: " + (streaming.mediamtx_log_tail() or "no output")
    finally:
        sc.stop()


def _tail(path, keep=None, count=8):
    try:
        text = path.read_text(encoding="utf-8", errors="replace").strip().splitlines()
    except OSError:
        return []
    if keep:
        text = [line for line in text if any(k in line for k in keep)]
    return text[-count:]


def _runtime_logs() -> list[str]:
    """What happened in the last real session: the live-view process logs."""
    import tempfile
    from pathlib import Path
    out = []
    for name in ("capture",):
        path = Path(tempfile.gettempdir()) / f"gta6lens_{name}.log"
        lines = _tail(path, count=8)
        if lines and not lines[0].startswith("---"):
            head = _tail(path, count=10_000)[:1]      # the "window capture rung=..." line
            lines = head + lines[-7:]
        if lines:
            when = time.strftime("%H:%M:%S", time.localtime(path.stat().st_mtime))
            out += ["", f"Live view {name} log (last written {when}):"] + lines
    camera = _tail(config.data_dir() / "camera.log", count=14)
    if camera:
        out += ["", "Camera log:"] + camera
    crash = config.data_dir() / "crash.log"
    if crash.is_file():
        text = crash.read_text(encoding="utf-8", errors="replace").rstrip().split("\n=== ")
        last = text[-1].splitlines()
        if len(last) > 1:                      # something was logged after the last start
            out += ["", "Last crash / error log:", "=== " + last[0]] + last[1:][-25:]
    phone = _tail(config.data_dir() / "phone.log", count=14)
    out += ["", "Phone player log:"] + (phone or ["(no phone has connected to the live view)"])
    srv_log = _tail(config.data_dir() / "server.log", count=8)
    if srv_log:
        out += ["", "Web server log:"] + srv_log
    return out


def _audio():
    from .recording import _LoopbackAudio
    a = _LoopbackAudio()
    try:
        if not a.available:
            return False, "no loopback device (recordings will be silent)"
        return True, f"{a._device['name']} ({a.rate} Hz)"
    finally:
        a.close()


def _firewall():
    """An inbound rule for THIS copy of GTA6Lens.exe (rules are per exe
    path). netsh's output can be empty or in the system's code page, so it
    is read as bytes and never trusted to exist."""
    exe = str(config.app_dir() / "GTA6Lens.exe").lower()
    r = subprocess.run(["netsh", "advfirewall", "firewall", "show", "rule", "name=all",
                        "dir=in", "verbose"], capture_output=True,
                       timeout=20, creationflags=0x08000000)
    raw = r.stdout or b""
    out = ""
    for enc in ("utf-8", "mbcs", "cp850", "latin-1"):
        try:
            out = raw.decode(enc).lower()
            break
        except (UnicodeDecodeError, LookupError):
            continue
    if not out.strip():
        return False, ("could not read the firewall rules (netsh gave no output); "
                       "run Allow-Firewall.bat from this folder to be sure")
    if exe in out:
        return True, "inbound rule present for this copy"
    if "gta6lens.exe" in out:
        return False, ("a rule exists for another GTA6Lens folder, not this one: run "
                       "Allow-Firewall.bat from this folder")
    return False, "no rule yet: run Allow-Firewall.bat if the phone can't connect"


def _network_profile():
    """Windows' Public network profile blocks phones even with the firewall
    rule (Allow-Firewall.bat only opens Private networks)."""
    r = subprocess.run(["powershell", "-NoProfile", "-Command",
                        "Get-NetConnectionProfile | ForEach-Object { $_.InterfaceAlias + '|' + "
                        "$_.NetworkCategory + '|' + $_.IPv4Connectivity }"],
                       capture_output=True, timeout=20, creationflags=0x08000000)
    rows = [line.split("|") for line in (r.stdout or b"").decode("utf-8", "replace").splitlines()
            if line.count("|") == 2]
    if not rows:
        return False, "could not read the network profile (check it is set to Private)"
    connected = [(n, c) for n, c, v in rows if v.strip().lower() in ("internet", "localnetwork")] or \
        [(n, c) for n, c, v in rows]
    public = [n for n, c in connected if c.strip().lower() == "public"]
    text = ", ".join(f"{n.strip()}: {c.strip()}" for n, c in connected)
    if public:
        return False, (f"{text}. Set {', '.join(public)} to Private (Windows Settings > Network "
                       "& internet > your network > Private), or phones can't connect")
    return True, text


def run() -> int:
    results = []
    _check(results, "Game", _game)
    _check(results, "ffmpeg", lambda: (config.find_ffmpeg() is not None,
                                        config.find_ffmpeg() or "missing"))
    _check(results, "Video encoder", lambda: (
        True, streaming.h264_encoder(config.find_ffmpeg())))
    _check(results, "Media server", _media_server)
    _check(results, "Web server", _web_server)
    _check(results, "PC audio", _audio)
    _check(results, "Network", lambda: (
        config.primary_lan_ip() != "127.0.0.1", ", ".join(config.lan_ipv4s()) or "no LAN address"))
    _check(results, "Network type", _network_profile)
    _check(results, "Firewall", _firewall)
    _check(results, "Camera mod", _camera_mod)
    _check(results, "Trainer", _trainer)

    lines = [f"GTA6Lens {__version__} self-test  {time.strftime('%Y-%m-%d %H:%M:%S')}",
             f"Windows {platform.version()}  Python {platform.python_version()}", ""]
    for ok, name, detail in results:
        lines.append(f"[{'OK ' if ok else 'BAD'}] {name:<14} {detail}")
    attach = _tail(config.data_dir() / "attach.log", count=8)
    if attach:
        lines += ["", "Last camera attach:"] + attach
    lines += _runtime_logs()
    report = _write_report("\n".join(lines) + "\n")
    import os
    if not os.environ.get("GTA6LENS_NO_OPEN"):   # set by automated checks
        try:
            if report:
                os.startfile(str(report))
        except Exception:
            pass
    return 0 if all(ok for ok, _, _ in results) else 1


def _write_report(text: str):
    """Next to GTA6Lens.exe where testers look for it; if that folder is
    read-only (e.g. Program Files), on the Desktop instead."""
    from pathlib import Path
    for folder in (config.app_dir(), Path.home() / "Desktop", config.data_dir()):
        path = folder / "GTA6Lens-selftest.txt"
        try:
            path.write_text(text, encoding="utf-8")
            return path
        except OSError:
            continue
    return None


def main():
    try:
        sys.exit(run())
    except Exception:
        _write_report(traceback.format_exc())
        sys.exit(2)
