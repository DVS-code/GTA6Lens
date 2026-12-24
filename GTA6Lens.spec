# PyInstaller spec for GTA6Lens — one self-contained windowed exe.
# Build:  py -3.12 -m PyInstaller GTA6Lens.spec --noconfirm
#
# Bundles the web client, MediaMTX, ffmpeg/ffprobe and the icons so end users
# need nothing installed. Recordings are written next to the exe at runtime
# (config.app_dir()), NOT inside the bundle.

from pathlib import Path

block_cipher = None
ROOT = Path(SPECPATH)

datas = [
    (str(ROOT / "web"), "web"),
    (str(ROOT / "assets"), "assets"),
    # names of props, people, vehicles and animations (tools/build_catalog.py)
    (str(ROOT / "gta6lens" / "data" / "catalog.json.gz"), "gta6lens/data"),
    (str(ROOT / "vendor" / "mediamtx" / "mediamtx.exe"), "vendor/mediamtx"),
    (str(ROOT / "vendor" / "mediamtx" / "LICENSE"), "vendor/mediamtx"),
    (str(ROOT / "vendor" / "ffmpeg" / "ffmpeg.exe"), "vendor/ffmpeg"),
    (str(ROOT / "vendor" / "ffmpeg" / "ffprobe.exe"), "vendor/ffmpeg"),
    # GTA6Lens's camera mod and its loader, built from mod/ and injector/ (build-native.bat)
    (str(ROOT / "vendor" / "companion" / "gta6lens_cam.dll"), "vendor/companion"),
    (str(ROOT / "vendor" / "companion" / "gta6lens-inject.exe"), "vendor/companion"),
]

# The bundled trainer (VITrainer), when build-native.bat made it: its source isn't in the public repository.
for name in ("vitrainer.dll", "VITrainer.toml", "vitrainer-pictures.exe", "VITRAINER-LICENSE.txt",
             "VITRAINER-LICENSE-catalog-and-themes.txt"):
    if (ROOT / "vendor" / "companion" / name).is_file():
        datas.append((str(ROOT / "vendor" / "companion" / name), "vendor/companion"))

a = Analysis(
    ["run.py"],
    pathex=[str(ROOT)],
    binaries=[],
    datas=datas,
    hiddenimports=["aiohttp", "qrcode", "pyaudiowpatch", "cryptography"],
    hookspath=[],
    runtime_hooks=[],
    excludes=["tkinter", "matplotlib", "PySide6.QtQuick", "PySide6.Qt3DCore"],
    cipher=block_cipher,
    noarchive=False,
)
pyz = PYZ(a.pure, a.zipped_data, cipher=block_cipher)

exe = EXE(
    pyz,
    a.scripts,
    [],
    exclude_binaries=True,
    name="GTA6Lens",
    debug=False,
    bootloader_ignore_signals=False,
    strip=False,
    upx=False,
    console=False,              # windowed app, no console
    icon=str(ROOT / "assets" / "gta6lens.ico"),
)
coll = COLLECT(
    exe,
    a.binaries,
    a.datas,
    strip=False,
    upx=False,
    name="GTA6Lens",
)
