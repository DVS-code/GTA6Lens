# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""GTA6Lens desktop app (PySide6).

The PC side of GTA6Lens: a quiet window that gets out of the way.
  - starts the web server + MediaMTX + capture with one button,
  - shows the pairing QR code, link and code for the phone,
  - reports live status (game, camera mod, live view, phone),
  - records, and splits/trims recordings.
"""
from __future__ import annotations

import io
import sys
import threading
import time
from pathlib import Path

import qrcode
from PySide6.QtCore import Qt, QTimer, QSize, Signal, QObject
from PySide6.QtGui import QPixmap, QFont, QIcon, QGuiApplication, QColor, QPalette
from PySide6.QtWidgets import (
    QApplication, QWidget, QLabel, QPushButton, QVBoxLayout, QHBoxLayout,
    QFrame, QScrollArea, QListWidget, QListWidgetItem, QLineEdit,
    QStackedWidget, QButtonGroup, QGridLayout,
)

from . import __version__, config, procjob, recording
from .core import Orchestrator

ASSETS = config.ASSETS_DIR

# One neutral dark, one accent (the phone page uses the same tokens).
BG = "#0e0e10"
SIDE = "#121215"
SURFACE = "#151518"
FIELD = "#1b1b1f"
LINE = "#232328"
LINE_HI = "#34343b"
TXT = "#f2f0f2"
MUTED = "#8a8790"
FAINT = "#56545b"
ACCENT = "#ff3d7f"
ACCENT_HI = "#ff5c93"
GOOD = "#3ddc97"
WARN = "#f2c14e"
BAD = "#ff5c5c"

FONT = "'Segoe UI Variable Text','Segoe UI',sans-serif"
DISPLAY = "'Segoe UI Variable Display','Segoe UI',sans-serif"
MONO = "'Cascadia Mono',Consolas,monospace"

QR_TILE = 212
PAGE_MARGINS = (40, 34, 40, 28)


def qr_pixmap(data: str, size: int = QR_TILE - 24) -> QPixmap:
    # Black on white with a full quiet zone and low error correction so the
    # modules stay large and phone cameras lock on quickly.
    qr = qrcode.QRCode(version=None, border=2, box_size=12,
                       error_correction=qrcode.constants.ERROR_CORRECT_L)
    qr.add_data(data)
    qr.make(fit=True)
    img = qr.make_image(fill_color="black", back_color="white").convert("RGB")
    buf = io.BytesIO(); img.save(buf, format="PNG")
    pm = QPixmap(); pm.loadFromData(buf.getvalue(), "PNG")
    return pm.scaled(size, size, Qt.KeepAspectRatio, Qt.FastTransformation)


def button(text, kind="secondary", height=40) -> QPushButton:
    b = QPushButton(text)
    b.setCursor(Qt.PointingHandCursor)
    b.setMinimumHeight(height)
    b.setStyleSheet(button_style(kind, height))
    return b


def button_style(kind="secondary", height=40) -> str:
    if kind == "link":
        return (f"QPushButton{{color:{MUTED};background:transparent;border:0;padding:0;"
                f"font:500 13px {FONT};text-align:left;}}"
                f"QPushButton:hover{{color:{TXT};}}"
                f"QPushButton:disabled{{color:{FAINT};}}")
    styles = {
        "primary": (f"color:#fff;background:{ACCENT};border:1px solid {ACCENT};",
                    f"background:{ACCENT_HI};border:1px solid {ACCENT_HI};"),
        "danger": (f"color:{BAD};background:transparent;border:1px solid {BAD};",
                   "background:rgba(255,92,92,0.08);"),
        "secondary": (f"color:{TXT};background:transparent;border:1px solid {LINE_HI};",
                      f"background:{FIELD};border:1px solid #45454d;"),
    }
    base, hover = styles[kind]
    return (f"QPushButton{{{base}border-radius:10px;padding:0 20px;font:600 13px {FONT};}}"
            f"QPushButton:hover{{{hover}}}"
            f"QPushButton:disabled{{color:{FAINT};background:transparent;border:1px solid {LINE};}}")


def panel() -> QFrame:
    f = QFrame()
    f.setObjectName("panel")
    f.setStyleSheet(f"QFrame#panel{{background:{SURFACE};border:1px solid {LINE};border-radius:12px;}}")
    return f


def label(text, size=13, color=TXT, weight=400, family=FONT) -> QLabel:
    l = QLabel(text)
    l.setStyleSheet(f"color:{color};font:{weight} {size}px {family};background:transparent;")
    return l


def title(text) -> QLabel:
    return label(text, 26, TXT, 600, DISPLAY)


def caps(text) -> QLabel:
    l = label(text.upper(), 11, MUTED, 600)
    l.setStyleSheet(l.styleSheet() + "letter-spacing:1.4px;")
    return l


class StatusRow(QWidget):
    """A status line: CAPTION, dot, value."""

    def __init__(self, caption: str, last=False):
        super().__init__()
        lay = QHBoxLayout(self); lay.setContentsMargins(0, 0, 0, 0); lay.setSpacing(10)
        self.title = caps(caption); self.title.setFixedWidth(112)
        self.dot = QLabel(); self.dot.setFixedSize(7, 7)
        self.value = label("—", 13, TXT); self.value.setWordWrap(True)
        lay.addWidget(self.title); lay.addWidget(self.dot, 0, Qt.AlignVCenter)
        lay.addWidget(self.value, 1)
        self.set(None, "—")

    def set(self, ok, text="", warn=False):
        color = GOOD if ok else (WARN if warn else (FAINT if ok is None else BAD))
        self.dot.setStyleSheet(f"background:{color};border-radius:3px;")
        self.value.setStyleSheet(f"color:{TXT if ok is not None else MUTED};font:400 13px {FONT};"
                                 "background:transparent;")
        self.value.setText(text)


class StatusPoller:
    """Polls the game and the session once a second on its own thread: a
    process snapshot, the game folder search and the camera mod refresh must
    never freeze the window. The UI reads the latest snapshot."""

    def __init__(self, orch):
        self.orch = orch
        self._lock = threading.Lock()
        self._snap = None
        self._stop = threading.Event()
        self._wake = threading.Event()
        self._thread = threading.Thread(target=self._run, daemon=True, name="g6l-status")
        self._thread.start()

    def snapshot(self):
        with self._lock:
            return self._snap

    def poke(self):
        """Poll again now (after Start / Stop)."""
        self._wake.set()

    def stop(self):
        self._stop.set()
        self._wake.set()

    def _run(self):
        while not self._stop.is_set():
            try:
                gs = self.orch.game_status()
                tr = self.orch.trainer_status(gs["pid"])
                st = None
                if self.orch.running:
                    self.orch.refresh_companion()
                    st = self.orch.status()
                with self._lock:
                    self._snap = {"game": gs, "status": st, "trainer": tr, "running": self.orch.running}
            except Exception:
                pass
            self._wake.wait(1.0)
            self._wake.clear()


class _BgRelay(QObject):
    """Hands a background result to its callback on the UI thread."""
    done = Signal(object, object)                 # callback, result

    def __init__(self):
        super().__init__()
        self.done.connect(self._call, Qt.QueuedConnection)

    def _call(self, callback, result):
        callback(result)


def _scroll_css() -> str:
    return (f"QScrollArea{{background:transparent;}}"
            f"QScrollArea > QWidget > QWidget{{background:transparent;}}"
            f"QScrollBar:vertical{{background:transparent;width:6px;}}"
            f"QScrollBar::handle:vertical{{background:{LINE_HI};border-radius:3px;min-height:30px;}}"
            f"QScrollBar::add-line,QScrollBar::sub-line{{height:0;}}"
            f"QScrollBar::add-page,QScrollBar::sub-page{{background:transparent;}}")


class MainWindow(QWidget):
    attachProgress = Signal(str)  # thread-safe progress -> hint

    def __init__(self, orch: Orchestrator):
        super().__init__()
        self.orch = orch
        self._attaching = False
        self._busy = False             # Start / Stop running in the background
        self._rec_busy = False         # a recording starting / finishing in the background
        self._qr_code = None           # the pairing code the QR shows
        self._rec_started = None
        self.poller = StatusPoller(orch)
        self._bg_relay = _BgRelay()               # created here: lives on the UI thread
        self.setWindowTitle("GTA6Lens")
        self.setMinimumSize(QSize(840, 440))
        pal = self.palette(); pal.setColor(QPalette.Window, QColor(BG)); self.setPalette(pal)
        self.setAutoFillBackground(True)
        ico = ASSETS / "gta6lens.ico"
        if ico.is_file():
            self.setWindowIcon(QIcon(str(ico)))
        self._build()
        # explicit queue: the attach thread emits these
        self.attachProgress.connect(self.hint.setText, Qt.QueuedConnection)
        self._timer = QTimer(self); self._timer.timeout.connect(self._refresh)
        self._timer.start(1000)
        self._refresh()

    # ------------------------------------------------------------------ UI
    def _build(self):
        root = QHBoxLayout(self); root.setContentsMargins(0, 0, 0, 0); root.setSpacing(0)

        # sidebar: name, pages, version
        side = QFrame(); side.setObjectName("side"); side.setFixedWidth(184)
        side.setStyleSheet(f"QFrame#side{{background:{SIDE};border-right:1px solid {LINE};}}")
        sl = QVBoxLayout(side); sl.setContentsMargins(18, 24, 18, 20); sl.setSpacing(2)
        brand = QHBoxLayout(); brand.setSpacing(10); brand.setContentsMargins(6, 0, 0, 0)
        logo = QLabel(); logo.setFixedSize(24, 24)
        tile = ASSETS / "icon_tile.png"
        if tile.is_file():
            logo.setPixmap(QPixmap(str(tile)).scaled(24, 24, Qt.KeepAspectRatio,
                                                     Qt.SmoothTransformation))
        word = QLabel(f"GTA6<span style='color:{ACCENT}'>Lens</span>")
        word.setTextFormat(Qt.RichText)
        word.setStyleSheet(f"color:{TXT};font:700 16px {DISPLAY};background:transparent;")
        brand.addWidget(logo); brand.addWidget(word); brand.addStretch(1)
        sl.addLayout(brand)
        sl.addSpacing(30)
        self.pages = QStackedWidget()
        self._pageButtons = QButtonGroup(self)
        for i, name in enumerate(("Camera", "Synthesizer", "Recordings", "Help")):
            b = QPushButton(name); b.setCheckable(True); b.setCursor(Qt.PointingHandCursor)
            b.setMinimumHeight(36)
            b.setStyleSheet(
                f"QPushButton{{color:{MUTED};background:transparent;border:0;border-radius:8px;"
                f"padding:0 12px;font:500 13px {FONT};text-align:left;}}"
                f"QPushButton:hover{{color:{TXT};}}"
                f"QPushButton:checked{{color:{TXT};background:{FIELD};}}")
            self._pageButtons.addButton(b, i); sl.addWidget(b)
        self._pageButtons.button(0).setChecked(True)
        self._pageButtons.idClicked.connect(self._on_page)
        sl.addStretch(1)
        ver = label(f"v{__version__}", 11, FAINT)
        ver.setContentsMargins(12, 0, 0, 0)
        sl.addWidget(ver)
        root.addWidget(side)

        main = QWidget(); ml = self._mainBox = QVBoxLayout(main); ml.setContentsMargins(*PAGE_MARGINS)
        self.pages.addWidget(self._build_dashboard())
        from .editor_ui import EditorPage
        self.synthPage = EditorPage(self.orch.director, self.orch.exporter, self._synth_connect, self._synth_state)
        self.pages.addWidget(self.synthPage)
        self.pages.addWidget(self._build_editor())
        self.pages.addWidget(self._build_help())
        ml.addWidget(self.pages)
        root.addWidget(main, 1)

    def _build_dashboard(self) -> QWidget:
        page = QWidget(); outer = QVBoxLayout(page)
        outer.setContentsMargins(0, 0, 0, 0); outer.setSpacing(0)
        outer.addWidget(title("Session"))
        outer.addSpacing(6)
        self.hint = label("", 13, MUTED); self.hint.setWordWrap(True)
        self.hint.setMinimumHeight(20); self.hint.setAlignment(Qt.AlignLeft | Qt.AlignTop)
        self.hint.setMaximumWidth(600)
        outer.addWidget(self.hint)
        outer.addSpacing(30)

        body = QHBoxLayout(); body.setSpacing(52)
        left = QVBoxLayout(); left.setSpacing(0)
        rows = QVBoxLayout(); rows.setSpacing(16)
        self.rowGame = StatusRow("Game")
        self.rowCompanion = StatusRow("Camera")
        self.rowLive = StatusRow("Live view")
        self.rowPhone = StatusRow("Phone")
        for r in (self.rowGame, self.rowCompanion, self.rowLive, self.rowPhone):
            rows.addWidget(r)
        from . import trainer
        from .widgets import Switch
        self.rowTrainer = StatusRow("Trainer")
        self.trainerSwitch = Switch(trainer.enabled(), f"Loads VITrainer by Mercy into the game together with the camera. Its menu: {trainer.MENU_KEYS}")
        self.trainerSwitch.clicked.connect(self._on_trainer)
        self.rowTrainer.layout().addWidget(self.trainerSwitch, 0, Qt.AlignVCenter)
        self.rowTrainer.setVisible(trainer.available())
        rows.addWidget(self.rowTrainer)
        left.addLayout(rows)
        left.addSpacing(34)

        bar = QHBoxLayout(); bar.setSpacing(10)
        self.startBtn = button("Start", "primary", 42); self.startBtn.setMinimumWidth(150)
        self.startBtn.clicked.connect(self._on_start_stop)
        self.recBtn = button("●  Record", "secondary", 42); self.recBtn.setMinimumWidth(130)
        self.recBtn.clicked.connect(self._on_record)
        self.recBtn.setEnabled(False)
        bar.addWidget(self.startBtn); bar.addWidget(self.recBtn); bar.addStretch(1)
        left.addLayout(bar)
        left.addSpacing(18)

        acts = QHBoxLayout(); acts.setSpacing(10)
        self.launchBtn = button("Launch game", "link", 22)
        self.attachBtn = button("Take camera", "link", 22)
        self.restartLiveBtn = button("Restart live view", "link", 22)
        self.restartLiveBtn.setToolTip("A black or frozen picture on the phone? This restarts the "
                                       "game capture without restarting GTA6Lens or the game.")
        self.launchBtn.clicked.connect(self._on_launch_game)
        self.attachBtn.clicked.connect(self._on_attach)
        self.restartLiveBtn.clicked.connect(self._on_restart_live)
        for i, b in enumerate((self.launchBtn, self.attachBtn, self.restartLiveBtn)):
            if i:
                acts.addWidget(label("·", 13, FAINT))
            acts.addWidget(b)
        acts.addStretch(1)
        left.addLayout(acts)
        left.addStretch(1)
        leftBox = QWidget(); leftBox.setFixedWidth(340); leftBox.setLayout(left)
        body.addWidget(leftBox, 0, Qt.AlignTop)

        right = QVBoxLayout(); right.setSpacing(0)
        self.qr = QLabel(); self.qr.setAlignment(Qt.AlignCenter); self.qr.setFixedSize(QR_TILE, QR_TILE)
        self._qr_idle_css = (f"background:{SURFACE};border:1px dashed {LINE_HI};border-radius:14px;"
                             f"color:{MUTED};font:13px {FONT};")
        self._qr_live_css = "background:#ffffff;border:0;border-radius:14px;"
        self.qr.setStyleSheet(self._qr_idle_css)
        self.qr.setText("Press Start to\nshow the code")
        right.addWidget(self.qr, 0, Qt.AlignHCenter)
        right.addSpacing(16)
        self.codeLab = label("— — — —", 20, TXT, 600, MONO)
        self.codeLab.setAlignment(Qt.AlignCenter)
        self.codeLab.setTextInteractionFlags(Qt.TextSelectableByMouse)
        self.codeLab.setStyleSheet(self.codeLab.styleSheet() + "letter-spacing:4px;")
        right.addWidget(self.codeLab)
        right.addSpacing(6)
        linkRow = QHBoxLayout(); linkRow.setSpacing(8)
        self.urlLab = label("Same Wi-Fi as this PC", 12, MUTED)
        self.urlLab.setAlignment(Qt.AlignCenter)
        self.urlLab.setTextInteractionFlags(Qt.TextSelectableByMouse)
        self.copyBtn = button("Copy link", "link", 20); self.copyBtn.setVisible(False)
        self.copyBtn.setStyleSheet(self.copyBtn.styleSheet() +
                                   f"QPushButton{{color:{ACCENT};font:600 12px {FONT};}}")
        self.copyBtn.clicked.connect(self._copy_link)
        linkRow.addStretch(1); linkRow.addWidget(self.urlLab); linkRow.addWidget(self.copyBtn)
        linkRow.addStretch(1)
        right.addLayout(linkRow)
        body.addLayout(right)
        body.addStretch(1)
        outer.addLayout(body)
        outer.addStretch(1)
        return page

    def _build_help(self) -> QWidget:
        scroll = QScrollArea(); scroll.setWidgetResizable(True)
        scroll.setFrameShape(QFrame.NoFrame)
        scroll.setStyleSheet(_scroll_css())
        inner = QWidget(); inner.setStyleSheet("background:transparent;")
        wrap = QVBoxLayout(inner); wrap.setContentsMargins(0, 0, 12, 0); wrap.setSpacing(0)
        wrap.addWidget(title("Help"))
        wrap.addSpacing(6)
        wrap.addWidget(label("Everything you need to film with your phone.", 13, MUTED))

        def section(name, rows):
            wrap.addSpacing(30)
            wrap.addWidget(caps(name))
            wrap.addSpacing(12)
            for num, head, text in rows:
                r = QHBoxLayout(); r.setSpacing(14); r.setContentsMargins(0, 0, 0, 14)
                n = label(f"{num:02d}", 12, ACCENT, 600, MONO); n.setFixedWidth(22)
                r.addWidget(n, 0, Qt.AlignTop)
                t = QLabel(f"<span style='color:{TXT};font-weight:600'>{head}</span><br>{text}")
                t.setWordWrap(True); t.setTextFormat(Qt.RichText); t.setMaximumWidth(640)
                t.setStyleSheet(f"color:{MUTED};font:13px {FONT};background:transparent;")
                r.addWidget(t, 1)
                wrap.addLayout(r)

        section("Get started", [
            (1, "Start GTA VI",
             "Use Launch game (Larp-More-Better or darner) or start it yourself, and "
             "load into story mode. Only the game window is captured, never your desktop."),
            (2, "Press Start",
             "GTA6Lens starts the live view, shows a QR code and loads its camera mod into the "
             "running game. Camera turns green; if it doesn't, press Take camera. Nothing in "
             "your game folder is changed."),
            (3, "Scan the code with your phone",
             "Same Wi-Fi as this PC. The first time, the browser warns about the certificate: "
             "on iPhone tap Show Details → visit this website. Then tap Tap to Start and allow "
             "Motion &amp; Orientation."),
        ])
        section("On the phone", [
            (1, "Recenter", "Hold the phone the way forward should be and tap the round arrow. "
                            "Only the heading resets; the horizon stays level."),
            (2, "Car View", "Ride along in whatever you're driving: Passenger, Driver, Window, "
                            "Bumper, Wheel or GAP. Move a view with the stick and HEIGHT, then "
                            "SAVE to keep it."),
            (3, "Freecam", "Walk the camera anywhere with the stick and HEIGHT. The ⋯ menu has "
                           "Run, Steadycam, Drone Inertia and the motion effects."),
            (4, "Record", "The record button films on this PC with the game's sound, cropped to "
                          "exactly what the phone shows."),
        ])
        section("Synthesizer", [
            (1, "Make a camera move", "Open Synthesizer and press Connect. Drag the picture to look, fly with "
                                      "W A S D, press K to keep a view. Fly on, press K again, then Space."),
            (2, "Add to it", "Click a spot on the car, or pick a prop, person or car and press Add. "
                             "Record a drive makes your own driving part of the scene."),
            (3, "Export", "A video with sound, a frame-by-frame smooth video, or a 360° video with sound. "
                          "Keep the game open and don't minimise it."),
            (4, "Make it smoother", "Larp-More-Better holds the game at 30 frames a second while another window is in "
                                    "front, like this one. In its launcher, set Background FPS to No cap."),
        ])
        from . import trainer
        if trainer.available():
            section("Trainer", [
                (1, "Open the menu", f"VITrainer by Mercy comes with GTA6Lens and loads together with the camera. In the "
                                     f"game press {trainer.MENU_KEYS}."),
                (2, "Switch it off", "The switch is on the Camera page. A trainer that is already in the game stays "
                                     "until the game closes."),
            ])
        section("If something's off", [
            (1, "The phone can't open the link",
             "Same Wi-Fi, the network set to Private, and GTA6Lens allowed through Windows "
             "Firewall (Allow-Firewall.bat)."),
            (2, "Black live view", "Make sure the game isn't minimized, then Restart live view."),
            (3, "The camera won't take",
             "Load into story mode (not a menu or loading screen) and press Take camera. "
             "GTA6Lens works with GTA VI 1.0.2.1."),
            (4, "The camera stopped after you started VITrainer yourself",
             "VITrainer's own launcher takes the camera's place in the game. Restart the game, and use "
             "the trainer that comes with GTA6Lens."),
            (5, "The camera hands back on its own",
             "Cutscenes and phone calls take the screen; it comes back when they end."),
        ])
        wrap.addStretch(1)
        inner.setMaximumWidth(760)              # lines stay readable in a wide window
        scroll.setWidget(inner)
        return scroll

    def _build_editor(self) -> QWidget:
        w = QWidget(); outer = QVBoxLayout(w)
        outer.setContentsMargins(0, 0, 0, 0); outer.setSpacing(0)
        head = QHBoxLayout(); head.setSpacing(16)
        head.addWidget(title("Recordings")); head.addStretch(1)
        refresh = button("Refresh", "link", 22); refresh.clicked.connect(self._load_recordings)
        folder = button("Open folder", "link", 22); folder.clicked.connect(self._open_recordings_folder)
        head.addWidget(refresh, 0, Qt.AlignBottom); head.addWidget(folder, 0, Qt.AlignBottom)
        outer.addLayout(head)
        outer.addSpacing(6)
        outer.addWidget(label("Saved on this PC in Videos\\GTA6Lens.", 13, MUTED))
        outer.addSpacing(24)

        body = QHBoxLayout(); body.setSpacing(32)
        listPanel = panel(); ll = QVBoxLayout(listPanel); ll.setContentsMargins(6, 6, 6, 6)
        self.clipList = QListWidget()
        self.clipList.setStyleSheet(
            f"QListWidget{{background:transparent;border:0;color:{TXT};font:13px {FONT};outline:0;}}"
            f"QListWidget::item{{padding:11px 12px;border-radius:8px;}}"
            f"QListWidget::item:hover{{background:{FIELD};}}"
            f"QListWidget::item:selected{{background:{FIELD};color:{TXT};"
            f"border-left:2px solid {ACCENT};}}")
        self.clipList.currentRowChanged.connect(self._on_clip_selected)
        ll.addWidget(self.clipList, 1)
        self.emptyLab = QLabel(f"<span style='color:{TXT};font-weight:600'>No recordings yet</span>"
                               f"<br>Press Record here or on the phone.")
        self.emptyLab.setTextFormat(Qt.RichText); self.emptyLab.setAlignment(Qt.AlignCenter)
        self.emptyLab.setStyleSheet(f"color:{MUTED};font:13px {FONT};background:transparent;")
        self.emptyLab.setVisible(False)
        ll.addWidget(self.emptyLab, 1)
        body.addWidget(listPanel, 3)

        cl = QVBoxLayout(); cl.setSpacing(8)
        field_css = (f"QLineEdit{{background:{FIELD};border:1px solid {LINE};border-radius:8px;"
                     f"color:{TXT};padding:9px 12px;font:13px {FONT};}}"
                     f"QLineEdit:focus{{border:1px solid {ACCENT};}}")
        cl.addWidget(caps("Split into scenes"))
        help_ = label("Cut points in seconds. Scenes are saved next to the clip, no re-encode.",
                      12, MUTED)
        help_.setWordWrap(True); help_.setMinimumHeight(34); cl.addWidget(help_)
        cl.addSpacing(4)
        self.cutsEdit = QLineEdit(); self.cutsEdit.setPlaceholderText("12, 47.5, 90")
        self.cutsEdit.setStyleSheet(field_css); cl.addWidget(self.cutsEdit)
        self.splitBtn = button("Split", "secondary", 38); self.splitBtn.clicked.connect(self._on_split)
        cl.addWidget(self.splitBtn, 0, Qt.AlignLeft)
        cl.addSpacing(26)
        cl.addWidget(caps("Trim"))
        cl.addSpacing(4)
        trimRow = QHBoxLayout(); trimRow.setSpacing(8)
        self.trimStart = QLineEdit(); self.trimStart.setPlaceholderText("Start (s)")
        self.trimEnd = QLineEdit(); self.trimEnd.setPlaceholderText("End (s)")
        for e in (self.trimStart, self.trimEnd):
            e.setStyleSheet(field_css); trimRow.addWidget(e)
        cl.addLayout(trimRow)
        self.trimBtn = button("Export trim", "secondary", 38); self.trimBtn.clicked.connect(self._on_trim)
        cl.addWidget(self.trimBtn, 0, Qt.AlignLeft)
        cl.addStretch(1)
        self.editorStatus = label("", 12, MUTED); self.editorStatus.setWordWrap(True)
        self.editorStatus.setMinimumHeight(34); self.editorStatus.setAlignment(Qt.AlignLeft | Qt.AlignBottom)
        cl.addWidget(self.editorStatus)
        body.addLayout(cl, 2)
        outer.addLayout(body, 1)
        return w

    # ------------------------------------------------------------- editor
    def _load_recordings(self):
        """List recordings (ffprobe per file, so off the UI thread)."""
        if getattr(self, "_listing", False):
            return
        self._listing = True
        self.editorStatus.setText("Loading recordings…")
        self._run_bg(recording.list_recordings, self._show_recordings)

    def _show_recordings(self, clips):
        self._listing = False
        self.clipList.clear()
        self._clips = clips or []
        for c in self._clips:
            dur = c["duration"]
            dtxt = f"{int(dur // 60)}:{int(dur % 60):02d}" if dur else "–:––"
            self.clipList.addItem(QListWidgetItem(
                f"{c['name'].replace('GTA6Lens_', '').replace('.mp4', '').replace('_', '  ')}"
                f"      {dtxt}  ·  {c['size_mb']} MB"))
        self.clipList.setVisible(bool(self._clips))
        self.emptyLab.setVisible(not self._clips)
        self.editorStatus.setText("")

    def _selected_clip(self):
        i = self.clipList.currentRow()
        clips = getattr(self, "_clips", [])
        return clips[i] if 0 <= i < len(clips) else None

    def _on_clip_selected(self, _row):
        c = self._selected_clip()
        if c and c["duration"]:
            self.trimEnd.setPlaceholderText(f"End (≤ {c['duration']:.1f} s)")

    def _on_split(self):
        c = self._selected_clip()
        if not c:
            self.editorStatus.setText("Select a recording first."); return
        try:
            cuts = [float(x) for x in self.cutsEdit.text().split(",") if x.strip()]
        except ValueError:
            self.editorStatus.setText("Cut points must be numbers of seconds."); return
        if not cuts:
            self.editorStatus.setText("Enter at least one cut point."); return
        self.editorStatus.setText("Splitting…"); self.splitBtn.setEnabled(False)
        self._run_bg(lambda: recording.split_at(c["path"], cuts), self._after_split)

    def _after_split(self, result):
        self.splitBtn.setEnabled(True)
        n = len(result or [])
        self.editorStatus.setText(f"Saved {n} scene{'s' if n != 1 else ''}." if n
                                  else "Couldn't split that recording.")

    def _on_trim(self):
        c = self._selected_clip()
        if not c:
            self.editorStatus.setText("Select a recording first."); return
        try:
            s = float(self.trimStart.text()); e = float(self.trimEnd.text())
        except ValueError:
            self.editorStatus.setText("Start and end must be numbers of seconds."); return
        self.editorStatus.setText("Exporting…"); self.trimBtn.setEnabled(False)
        self._run_bg(lambda: recording.trim(c["path"], s, e), self._after_trim)

    def _after_trim(self, result):
        self.trimBtn.setEnabled(True)
        self.editorStatus.setText(f"Saved {Path(result).name}" if result
                                  else "Couldn't export that trim.")
        self._load_recordings()

    def _open_recordings_folder(self):
        import os
        try:
            os.startfile(str(config.recordings_dir()))
        except Exception:
            pass

    def _run_bg(self, fn, done):
        """Run a blocking call off the UI thread; `done(result)` on the UI
        thread. The result travels through _BgRelay (a QObject living on the
        UI thread, queued connection): calling `done` straight from the
        worker ran it on the worker thread, and drawing there (the QR code
        after Start) crashed the app."""
        relay = self._bg_relay

        def work():
            try:
                r = fn()
            except Exception:
                import traceback; traceback.print_exc()
                r = None
            relay.done.emit(done, r)
        threading.Thread(target=work, daemon=True, name="g6l-bg").start()

    # ------------------------------------------------------------ actions
    def _on_page(self, idx):
        self.pages.setCurrentIndex(idx)
        # the Synthesizer fills the window; it wants a big one
        self._mainBox.setContentsMargins(*((0, 0, 0, 0) if idx == 1 else PAGE_MARGINS))
        if idx == 1 and not self.isMaximized():
            room = self.screen().availableGeometry()
            width, height = min(1500, room.width() - 40), min(900, room.height() - 60)
            if self.width() < width or self.height() < height:
                self.resize(max(self.width(), width), max(self.height(), height))
                at = self.frameGeometry()
                at.moveLeft(max(room.left(), min(at.left(), room.right() - at.width())))
                at.moveTop(max(room.top(), min(at.top(), room.bottom() - at.height())))
                self.move(at.topLeft())
        if idx == 2:
            self._load_recordings()

    def _synth_connect(self):
        """The Synthesizer's Connect button: whatever is missing, next step."""
        snap = self.poller.snapshot()
        if snap and not snap["game"]["running"]:
            self._on_launch_game()
        elif not self.orch.running:
            self._on_start_stop()
        else:
            self._on_attach()

    def _synth_state(self):
        """(connected, what to do, whether the button helps) for the Synthesizer."""
        link, snap = self.orch.link, self.poller.snapshot()
        if link is not None and not link.lost:
            if not link.scene_supported:
                return False, "The game still runs an older camera mod. Restart the game once.", False
            return True, "", False
        if snap is None:
            return False, "Looking for the game…", False
        if not snap["game"]["running"]:
            return False, "Start GTA VI to see and film your scene here. You can edit without it.", snap["game"]["installed"]
        if self._busy or self._attaching:
            return False, "Connecting to the game…", False
        return False, "GTA VI is running. Connect to see and film your scene here.", True

    def _on_launch_game(self):
        self.launchBtn.setEnabled(False)
        if self.orch.launch_game():
            self.hint.setText("Starting GTA VI… load into story mode when it's up.")
        else:
            self.hint.setText("Couldn't find Larp or darner to start the game with. Start it yourself: "
                              "GTA6Lens finds it once it runs.")

    def _on_attach(self):
        if self._attaching:
            return
        self._attaching = True
        self.attachBtn.setEnabled(False)
        self.hint.setText("Taking the camera…")
        self._run_bg(lambda: self.orch.attach_companion(progress=self.attachProgress.emit),
                     self._attach_done)

    def _on_trainer(self, on):
        self.trainerSwitch.setEnabled(False)

        def done(_):
            self.trainerSwitch.setEnabled(True)
            self.poller.poke()
        self._run_bg(lambda: self.orch.set_trainer(on), done)

    def _show_trainer(self, tr, game_on, session_on):
        state, on = tr["state"], tr["enabled"]
        if self.trainerSwitch.isEnabled() and self.trainerSwitch.isChecked() != on:
            self.trainerSwitch.setChecked(on)
        if state == "running":
            self.rowTrainer.set(True, "F4 opens its menu" if on else "off after a restart")
        elif tr["error"] and on:
            self.rowTrainer.set(False, tr["error"])
        elif state == "waiting":
            self.rowTrainer.set(False, "starts in story mode" if on else "off after a restart", warn=True)
        elif on:
            self.rowTrainer.set(None, "loads with the camera" if session_on or not game_on else "loads on Start")
        else:
            self.rowTrainer.set(None, "off")

    AUTO_RETRY_SECONDS = 15
    AUTO_MAX_TRIES = 80              # ~20 minutes of menus / loading per game launch
    # failures a retry can't fix (only a game restart or a reinstall can)
    AUTO_FINAL = ("wasn't found in the running game", "is missing", "Another Z-ROX mod",
                  "Loading the camera mod failed")

    def _attach_done(self, res, auto=False):
        ok, msg = res if res else (False, "Something went wrong taking the camera.")
        if ok or not auto:
            self.hint.setText(msg)
        elif any(f in msg for f in self.AUTO_FINAL):
            self._auto_give_up = True
            self.hint.setText(msg)
        else:
            self.hint.setText(f"{msg}  Trying again in {self.AUTO_RETRY_SECONDS} s "
                              "(or press Take camera).")
        self._attaching = False

    def _try_auto_attach(self, gs):
        """Once started and the game is up but not linked, take the camera
        automatically, and keep trying every AUTO_RETRY_SECONDS while the
        player is still in menus or loading (the mod is loaded once per game
        session; later tries only look for it)."""
        pid = gs["pid"]
        if getattr(self, "_auto_pid", None) != pid:
            self._auto_pid, self._auto_tries, self._auto_next = pid, 0, 0.0
            self._auto_give_up = False
        if self._attaching or self._auto_give_up or self._auto_tries >= self.AUTO_MAX_TRIES \
                or time.monotonic() < self._auto_next:
            return
        self._attaching = True
        self._auto_tries += 1
        self._auto_next = time.monotonic() + self.AUTO_RETRY_SECONDS
        self.hint.setText("Game found — taking the camera…")
        self._run_bg(lambda: self.orch.attach_companion(progress=self.attachProgress.emit),
                     lambda res: self._attach_done(res, auto=True))

    def _on_restart_live(self):
        self.orch.stream.restart_live()
        self.hint.setText("Live view restarting… the phone reconnects on its own in a few seconds.")

    def _on_start_stop(self):
        """Start / Stop run off the UI thread (they wait on MediaMTX and the
        web server); the QR code follows the running session (_sync_qr)."""
        if self._busy:
            return
        self._busy = True
        self.startBtn.setEnabled(False)
        stopping = self.orch.running
        self.startBtn.setText("Stopping…" if stopping else "Starting…")
        if stopping:
            self._set_rec_button(False)

        def done(_):
            self._busy = False
            self.startBtn.setEnabled(True)
            self.poller.poke()
            self._refresh()
        self._run_bg(self.orch.stop if stopping else (lambda: self.orch.start(start_capture=True)), done)

    def _sync_qr(self):
        """Show the running session's pairing QR, or the idle placeholder."""
        code = self.orch.pair_code() if self.orch.running and self.orch.server else None
        key = (code, self.orch.client_url()) if code else None
        if key == self._qr_code:
            return
        self._qr_code = key
        if code is None:
            self.qr.clear(); self.qr.setStyleSheet(self._qr_idle_css)
            self.qr.setText("Press Start to\nshow the code")
            self.codeLab.setText("— — — —")
            self.urlLab.setText("Same Wi-Fi as this PC")
            self.copyBtn.setVisible(False)
            return
        url = self.orch.client_url()
        # The QR carries the code, so scanning opens the page ready to go.
        self._link = f"{url}?code={code}"
        # fp = the certificate fingerprint, for the iPhone app (browsers ignore it)
        from . import tls
        fp = tls.cert_fingerprint()
        qr_link = f"{self._link}&fp={fp}" if fp else self._link
        self.qr.setStyleSheet(self._qr_live_css)
        self.qr.setPixmap(qr_pixmap(qr_link))
        self.codeLab.setText(f"{code[:4]} {code[4:]}")
        self.urlLab.setText(url.replace("https://", ""))
        self.copyBtn.setVisible(True)

    def _copy_link(self):
        QGuiApplication.clipboard().setText(getattr(self, "_link", ""))
        self.copyBtn.setText("Copied"); QTimer.singleShot(1500, lambda: self.copyBtn.setText("Copy link"))

    def _on_record(self):
        """Stopping waits for ffmpeg to finish the file: off the UI thread."""
        if self._rec_busy:
            return
        self._rec_busy = True
        self.recBtn.setEnabled(False)

        def done(rec):
            self._rec_busy = False
            self.recBtn.setEnabled(self.orch.running)
            self._set_rec_button(bool(rec))
            if not rec:
                err = self.orch.recorder.last_error
                if err and not self.orch.recorder.current_path:
                    self.hint.setText(f"Recording: {err}")
                if self.pages.currentIndex() == 2:
                    self._load_recordings()
        self._run_bg(self.orch.toggle_recording, done)

    _no_phone_since = None

    def _set_rec_button(self, on: bool):
        self._rec_started = time.time() if on else None
        self.recBtn.setText("■  Stop  0:00" if on else "●  Record")
        self.recBtn.setStyleSheet(button_style("danger" if on else "secondary", 48))

    # ------------------------------------------------------------ refresh
    def _refresh(self):
        snap = self.poller.snapshot()
        running = self.orch.running
        self._sync_qr()
        if snap is None:
            self.rowGame.set(None, "checking…")
            return
        gs = snap["game"]
        if gs["running"]:
            self.rowGame.set(True, "running")
        elif gs["installed"]:
            self.rowGame.set(False, "not running", warn=True)
        else:
            self.rowGame.set(False, "game folder not found")
        self.launchBtn.setEnabled(gs["installed"] and not gs["running"])
        self._show_trainer(snap["trainer"], gs["running"], running)

        if not self._busy and self.startBtn.text() != ("Stop" if running else "Start"):
            self.startBtn.setText("Stop" if running else "Start")
            self.startBtn.setStyleSheet(button_style("secondary" if running else "primary", 48))
        if self.recBtn.isEnabled() != running and not self._busy and not self._rec_busy:
            self.recBtn.setEnabled(running)
        if self._rec_started:
            s = int(time.time() - self._rec_started)
            self.recBtn.setText(f"■  Stop  {s // 60}:{s % 60:02d}")
        if not self.orch.recorder.is_recording() and self._rec_started:
            self._set_rec_button(False)
            threading.Thread(target=self.orch.recorder.stop, daemon=True).start()  # tidy it up

        if not running:
            self._no_phone_since = None
            self.rowCompanion.set(None, "—"); self.rowLive.set(None, "—")
            self.rowPhone.set(None, "—")
            self.attachBtn.setEnabled(False)
            self.hint.setText("Start GTA VI, then press Start." if not gs["running"]
                              else "Press Start, then scan the code with your phone.")
            return

        st = snap["status"]
        if st is None:                         # started a moment ago: the poller catches up
            return
        if st.get("server_error"):
            self.rowPhone.set(False, "phone page not running")
            self.hint.setText(st["server_error"])
            return
        if st.get("tls_error"):
            self.rowPhone.set(False, "no HTTPS certificate")
            self.hint.setText("The phone page has no HTTPS certificate, so phones can't connect "
                              f"({st['tls_error']}). Press Stop, then Start, to make a new one; "
                              "if it stays, run Self-Test.bat and send the report.")
            return
        if st["companion"] and st.get("module") == "no response":
            self.rowCompanion.set(False, "not responding (restart the game if it stays)", warn=True)
        elif st["companion"] and st.get("camera_wait"):
            self.rowCompanion.set(False, "waiting: " + st["camera_wait"], warn=True)
        elif st["companion"]:
            self.rowCompanion.set(True, "ready")
        elif self._attaching:
            self.rowCompanion.set(False, "connecting…", warn=True)
        else:
            self.rowCompanion.set(False, "not connected", warn=True)
        if st["mediamtx"] and st["capture"]:
            self.rowLive.set(True, st.get("capture_mode") or "streaming")
        elif st["mediamtx"]:
            self.rowLive.set(False, "waiting for the game window", warn=True)
        else:
            self.rowLive.set(False, "media server down")
        self.rowPhone.set(st["clients"] > 0, "connected" if st["clients"] else "waiting",
                          warn=not st["clients"])

        self.attachBtn.setEnabled(gs["running"] and not st["companion"] and not self._attaching)
        if gs["running"] and not st["companion"]:
            self._try_auto_attach(gs)
        if not gs["running"]:
            self.hint.setText("Waiting for GTA VI.")
        elif st["companion"] and st["clients"] and st.get("camera_wait"):
            self.hint.setText("The phone is connected, but the camera is waiting: "
                              f"{st['camera_wait']}. It takes over as soon as that ends.")
        elif st["companion"] and st["clients"]:
            self.hint.setText("All set. The phone has the camera.")
        elif st["companion"]:
            if self._no_phone_since is None:
                self._no_phone_since = time.monotonic()
            if time.monotonic() - self._no_phone_since > 60:
                self.hint.setText(
                    "No phone yet? Same Wi-Fi as this PC, the network set to Private, "
                    "Allow-Firewall.bat run from this folder, and on Android allow your "
                    "browser's Nearby devices permission (Settings > Apps > Chrome > "
                    "Permissions), then reopen the browser.")
            else:
                self.hint.setText("Ready. Scan the code with your phone.")
        if st["clients"]:
            self._no_phone_since = None


def _set_app_user_model_id():
    """So Windows groups the taskbar icon under our app identity, not python."""
    if sys.platform == "win32":
        try:
            import ctypes
            ctypes.windll.shell32.SetCurrentProcessExplicitAppUserModelID("GTA6Lens.App")
        except Exception:
            pass


_instance_mutex = None


def _already_running() -> bool:
    """One GTA6Lens at a time: a second launch brings the first to the
    front instead of fighting it for the ports and the game camera."""
    global _instance_mutex
    try:
        import ctypes
        k32, u32 = ctypes.windll.kernel32, ctypes.windll.user32
        _instance_mutex = k32.CreateMutexW(None, False, r"Local\GTA6Lens.App")
        if k32.GetLastError() != 183:            # ERROR_ALREADY_EXISTS
            return False
        hwnd = u32.FindWindowW(None, "GTA6Lens")
        if hwnd:
            u32.ShowWindow(hwnd, 9)              # SW_RESTORE
            u32.SetForegroundWindow(hwnd)
        return True
    except Exception:
        return False


_crash_file = None


def _crash_log():
    """The windowed app has no console: a hard crash (and any uncaught Python
    error) goes to %LOCALAPPDATA%/GTA6Lens/crash.log for the self-test."""
    global _crash_file
    import faulthandler
    import traceback
    try:
        path = config.data_dir() / "crash.log"
        if path.is_file() and path.stat().st_size > 500_000:
            path.replace(path.with_suffix(".old.log"))
        _crash_file = open(path, "a", encoding="utf-8")
        stamp = time.strftime('%Y-%m-%d %H:%M:%S')
        _crash_file.write(f"\n=== GTA6Lens {__version__} started {stamp}\n")
        _crash_file.flush()
        faulthandler.enable(file=_crash_file, all_threads=True)

        def hook(kind, value, tb):
            _crash_file.write("".join(traceback.format_exception(kind, value, tb)))
            _crash_file.flush()
        sys.excepthook = hook
        threading.excepthook = lambda a: hook(a.exc_type, a.exc_value, a.exc_traceback)
    except OSError:
        pass


def run():
    if _already_running():
        sys.exit(0)
    _crash_log()
    _set_app_user_model_id()
    procjob.full_speed()
    sys.setswitchinterval(0.001)          # the camera's 90 poses a second don't wait for the window's painting
    app = QApplication(sys.argv)
    app.setFont(QFont("Segoe UI", 10))
    ico = ASSETS / "gta6lens.ico"
    if ico.is_file():
        app.setWindowIcon(QIcon(str(ico)))
    orch = Orchestrator()
    win = MainWindow(orch)
    win.resize(880, 470)
    win.show()
    code = app.exec()
    orch.exporter.cancel()
    orch.exporter.join(5)
    orch.director.close()
    orch.stop()
    sys.exit(code)


if __name__ == "__main__":
    run()
