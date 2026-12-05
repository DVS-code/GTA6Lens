# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""Central configuration + path discovery for GTA6Lens."""
from __future__ import annotations

import os
import shutil
import sys
from pathlib import Path


def resource_root() -> Path:
    """Base dir for bundled resources (web/, vendor/, assets/).

    When frozen by PyInstaller, data is unpacked to sys._MEIPASS. In dev it's
    the project root (one level above this package).
    """
    if getattr(sys, "frozen", False):
        return Path(getattr(sys, "_MEIPASS", Path(sys.executable).parent))
    return Path(__file__).resolve().parent.parent

# --- ports (LAN) ---
WEB_PORT = 8787            # our control/client web server + pose websocket
# MediaMTX ports. Deliberately NOT MediaMTX's defaults (8554/8889/8189/9997),
# so another app's MediaMTX running at the same time doesn't block ours.
MEDIAMTX_RTSP_PORT = 8654    # ffmpeg publishes here (loopback)
MEDIAMTX_WEBRTC_PORT = 8989  # WHEP signalling (proxied through WEB_PORT)
MEDIAMTX_WEBRTC_UDP = 8289   # WebRTC media to the phone
MEDIAMTX_API_PORT = 9897     # loopback
STREAM_PATH = "gta6"       # MediaMTX path name; WHEP url = /gta6/whep

# --- capture defaults ---
CAPTURE_FPS = 60
CAPTURE_BITRATE = "12M"
CAPTURE_BITRATE_BPS = 12_000_000

PROJECT_ROOT = resource_root()
VENDOR = PROJECT_ROOT / "vendor"
WEB_DIR = PROJECT_ROOT / "web"
ASSETS_DIR = PROJECT_ROOT / "assets"


def mediamtx_exe() -> Path:
    return VENDOR / "mediamtx" / "mediamtx.exe"


def find_ffmpeg() -> str | None:
    """Prefer the bundled ffmpeg, then one on PATH."""
    c = VENDOR / "ffmpeg" / "ffmpeg.exe"
    if c.is_file():
        return str(c)
    return shutil.which("ffmpeg")


def find_ffprobe() -> str | None:
    c = VENDOR / "ffmpeg" / "ffprobe.exe"
    if c.is_file():
        return str(c)
    return shutil.which("ffprobe")


def app_dir() -> Path:
    """The folder the app runs from — next to the .exe when frozen, else the
    project root. Recordings live here."""
    if getattr(sys, "frozen", False):
        return Path(sys.executable).resolve().parent
    return Path(__file__).resolve().parent.parent


def _videos_folder() -> Path:
    """The user's Videos folder (follows OneDrive/redirection)."""
    if sys.platform == "win32":
        try:
            import ctypes
            import uuid
            from ctypes import wintypes
            folder_id = uuid.UUID("18989B1D-99B5-455B-841C-AB7C74E4DDFC")  # FOLDERID_Videos
            guid = (ctypes.c_byte * 16).from_buffer_copy(folder_id.bytes_le)
            out = ctypes.c_wchar_p()
            if ctypes.windll.shell32.SHGetKnownFolderPath(
                    ctypes.byref(guid), 0, None, ctypes.byref(out)) == 0:
                path = out.value
                ctypes.windll.ole32.CoTaskMemFree(out)
                if path:
                    return Path(path)
        except Exception:
            pass
    return Path.home() / "Videos"


def recordings_dir() -> Path:
    """Videos/GTA6Lens -- outside the app folder, so updating, re-unzipping
    or rebuilding GTA6Lens can never delete a recording."""
    d = _videos_folder() / "GTA6Lens"
    d.mkdir(parents=True, exist_ok=True)
    return d


def data_dir() -> Path:
    """Per-user app data (%LOCALAPPDATA%/GTA6Lens): certificate, sessions,
    presets. Survives updates, so phones keep trusting the same certificate."""
    d = Path(os.environ.get("LOCALAPPDATA") or Path.home()) / "GTA6Lens"
    d.mkdir(parents=True, exist_ok=True)
    return d


def _is_virtual_ip(ip: str) -> bool:
    """Addresses a phone on the same Wi-Fi can't reach: Tailscale CGNAT
    (100.64/10) and the common VirtualBox/Hyper-V/VMware host-only ranges."""
    import ipaddress
    try:
        a = ipaddress.ip_address(ip)
    except ValueError:
        return True
    if a in ipaddress.ip_network("100.64.0.0/10"):   # CGNAT / Tailscale
        return True
    if a in ipaddress.ip_network("192.168.56.0/24"):  # VirtualBox host-only
        return True
    return False


def lan_ipv4s() -> list[str]:
    """Reachable private IPv4 addresses, best (default-route, non-virtual) first.

    A UDP connect to a public address (sends nothing) reveals the interface
    Windows would use, then we add other
    private addresses, filtering out VPN/virtual adapters a phone can't reach.
    """
    import socket as _s
    import ipaddress

    real: list[str] = []
    virtual: list[str] = []

    def add(ip: str):
        if not ip:
            return
        try:
            a = ipaddress.ip_address(ip)
        except ValueError:
            return
        if a.version != 4 or a.is_loopback or a.is_link_local \
           or a.is_multicast or a.is_unspecified:
            return
        if ip in real or ip in virtual:
            return
        (virtual if _is_virtual_ip(ip) else real).append(ip)

    # default route interface (the one Windows uses to reach the internet)
    try:
        s = _s.socket(_s.AF_INET, _s.SOCK_DGRAM)
        s.connect(("8.8.8.8", 80))
        add(s.getsockname()[0])
        s.close()
    except OSError:
        pass
    # hostname addresses
    try:
        for info in _s.getaddrinfo(_s.gethostname(), None, _s.AF_INET):
            add(info[4][0])
    except OSError:
        pass
    # real (physical Wi-Fi/Ethernet) first, virtual/VPN last as a fallback
    return real + virtual


def primary_lan_ip() -> str:
    ips = lan_ipv4s()
    return ips[0] if ips else "127.0.0.1"
