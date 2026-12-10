# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""The Synthesizer page of the desktop app: a timeline like a video editor's.

  * Camera track: shots as blocks, keys as diamonds. Click a key to edit it
    below; drag it to retime it; drag a shot's right edge to lengthen it.
  * The ruler: click or drag to move the playhead (the camera shows that
    moment in game). Mouse wheel zooms around the pointer, Shift + wheel
    scrolls, double-click fits everything in view.
  * Move the camera: drag the pads (or W A S D, Q / E, the arrow keys) to fly
    the camera in game from the PC, then press Key to keep the view.
  * Keys: Space play / pause, K key, Delete, Ctrl+Z / Ctrl+Y, Home stop.
"""
from __future__ import annotations

import math
import time

from PySide6.QtCore import Qt, QTimer, QRectF, QPointF, Signal
from PySide6.QtGui import QColor, QPainter, QPen, QPolygonF, QFont, QKeySequence, QShortcut, QFontMetrics
from PySide6.QtWidgets import (
    QWidget, QHBoxLayout, QVBoxLayout, QComboBox, QDoubleSpinBox, QGridLayout, QLineEdit, QSizePolicy,
    QPushButton, QFrame,
)

from . import synth
from . import desktop as ui

WORLD_COL = QColor(ui.ACCENT)
CAR_COL = QColor("#4ea8ff")
RULER_H = 26
CAM_Y, CAM_H = 34, 60
TIMELINE_H = CAM_Y + CAM_H + 12
DIAMOND = 7


def fmt_time(t: float) -> str:
    t = max(0.0, t)
    m, s = divmod(t, 60.0)
    return f"{int(m):02d}:{s:04.1f}"


def combo_css() -> str:
    return (f"QComboBox{{color:{ui.TXT};background:{ui.FIELD};border:1px solid {ui.LINE_HI};border-radius:8px;"
            f"padding:4px 10px;font:500 13px {ui.FONT};}}"
            f"QComboBox QAbstractItemView{{color:{ui.TXT};background:{ui.FIELD};"
            f"selection-background-color:{ui.LINE_HI};}}")


def field_css() -> str:
    return (f"QDoubleSpinBox,QLineEdit{{color:{ui.TXT};background:{ui.FIELD};border:1px solid {ui.LINE_HI};"
            f"border-radius:7px;padding:3px 6px;font:500 13px {ui.MONO};}}"
            f"QDoubleSpinBox:disabled,QLineEdit:disabled{{color:{ui.FAINT};border:1px solid {ui.LINE};}}"
            "QDoubleSpinBox::up-button,QDoubleSpinBox::down-button{width:0;height:0;border:0;}")


class Timeline(QWidget):
    """The painted timeline. Reads the deck under the Studio's lock; every
    change goes through studio.edit / seek."""

    selectionChanged = Signal()

    def __init__(self, studio):
        super().__init__()
        self.studio = studio
        self.pps = 60.0              # pixels per second
        self.offset = 0.0            # seconds at the left edge
        self._drag = None            # ("scrub",) / ("key", si, ki, dx) / ("edge", si)
        self._fitted = False
        self.setMinimumHeight(TIMELINE_H)
        self.setMouseTracking(True)
        self.setFocusPolicy(Qt.StrongFocus)
        self.setSizePolicy(QSizePolicy.Expanding, QSizePolicy.Fixed)

    # ---- mapping ----
    def x_of(self, t):
        return 12 + (t - self.offset) * self.pps

    def t_of(self, x):
        return self.offset + (x - 12) / self.pps

    def fit(self):
        dur = max(4.0, self.studio.deck.duration + 1.0)
        self.pps = max(4.0, min(400.0, (self.width() - 36) / dur))
        self.offset = 0.0
        self.update()

    def resizeEvent(self, e):
        if not self._fitted and self.width() > 100:
            self._fitted = True
            self.fit()
        super().resizeEvent(e)

    # ---- painting ----
    def paintEvent(self, _):
        st = self.studio
        with st._lock:
            seq = st.deck.seq
            shots = [(s.name, s.space, s.length, [k.t for k in s.keys]) for s in seq.shots]
            sel = st.deck.selected
            playhead = st.deck.time(time.perf_counter()) if st.deck.playing else st.deck.playhead
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        w, h = self.width(), self.height()
        p.fillRect(0, 0, w, h, QColor(ui.SURFACE))
        # ruler
        p.fillRect(0, 0, w, RULER_H, QColor(ui.FIELD))
        step = next(s for s in (0.1, 0.2, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600) if s * self.pps >= 52)
        t = math.floor(self.offset / step) * step
        p.setFont(QFont("Segoe UI", 8))
        while self.x_of(t) < w:
            x = self.x_of(t)
            if x >= 0:
                p.setPen(QPen(QColor(ui.LINE_HI), 1))
                p.drawLine(QPointF(x, RULER_H - 7), QPointF(x, RULER_H))
                p.setPen(QColor(ui.MUTED))
                p.drawText(QPointF(x + 3, 15), f"{t:g}s" if t < 60 else fmt_time(t))
                p.setPen(QPen(QColor(ui.LINE), 1))
                p.drawLine(QPointF(x, RULER_H), QPointF(x, h))
            sub = self.x_of(t + step / 2)
            if 0 <= sub < w:
                p.setPen(QPen(QColor(ui.LINE_HI), 1))
                p.drawLine(QPointF(sub, RULER_H - 4), QPointF(sub, RULER_H))
            t += step
        # track captions
        p.setPen(QColor(ui.FAINT))
        p.setFont(QFont("Segoe UI", 7, QFont.DemiBold))
        # camera track
        start = 0.0
        if not shots:
            p.setPen(QColor(ui.MUTED))
            p.setFont(QFont("Segoe UI", 9))
            p.drawText(QRectF(14, CAM_Y, w - 28, CAM_H), Qt.AlignVCenter | Qt.AlignLeft,
                       "Frame a shot with your phone (or the game camera) and press Key. "
                       "Move, press Key again. Then Play.")
        for si, (name, space, length, keys) in enumerate(shots):
            col = WORLD_COL if space == "world" else CAR_COL
            x0, x1 = self.x_of(start), self.x_of(start + length)
            r = QRectF(x0 + 1, CAM_Y, max(4.0, x1 - x0 - 2), CAM_H)
            fill = QColor(col); fill.setAlpha(38)
            p.setPen(QPen(col, 1.2))
            p.setBrush(fill)
            p.drawRoundedRect(r, 7, 7)
            p.setPen(QColor(ui.TXT))
            p.setFont(QFont("Segoe UI", 8, QFont.DemiBold))
            label = f"{name} · {'world' if space == 'world' else 'rides on car'}"
            p.drawText(r.adjusted(8, 3, -6, 0), Qt.AlignTop | Qt.AlignLeft,
                       QFontMetrics(p.font()).elidedText(label, Qt.ElideRight, int(max(0, r.width() - 14))))
            # the path between keys
            cy = CAM_Y + CAM_H * 0.64
            if len(keys) > 1:
                p.setPen(QPen(col, 2))
                p.drawLine(QPointF(self.x_of(start + keys[0]), cy), QPointF(self.x_of(start + keys[-1]), cy))
            for ki, kt in enumerate(keys):
                x = self.x_of(start + kt)
                d = DIAMOND + (2 if sel == (si, ki) else 0)
                poly = QPolygonF([QPointF(x, cy - d), QPointF(x + d, cy), QPointF(x, cy + d), QPointF(x - d, cy)])
                p.setPen(QPen(QColor("#ffffff") if sel == (si, ki) else col.darker(130), 1.5))
                p.setBrush(QColor("#ffffff") if sel == (si, ki) else col)
                p.drawPolygon(poly)
            # the right edge handle
            p.setPen(QPen(col.lighter(130), 2))
            p.drawLine(QPointF(x1 - 3, CAM_Y + 12), QPointF(x1 - 3, CAM_Y + CAM_H - 12))
            start += length
        # the playhead
        x = self.x_of(playhead)
        p.setPen(QPen(QColor(ui.TXT), 1.5))
        p.drawLine(QPointF(x, 0), QPointF(x, h))
        p.setBrush(QColor(ui.TXT)); p.setPen(Qt.NoPen)
        p.drawPolygon(QPolygonF([QPointF(x - 6, 0), QPointF(x + 6, 0), QPointF(x, 9)]))
        p.end()

    # ---- hit tests ----
    def _hit(self, pos):
        x, y = pos.x(), pos.y()
        if y < RULER_H:
            return ("ruler",)
        st = self.studio
        with st._lock:
            start = 0.0
            for si, s in enumerate(st.deck.seq.shots):
                x1 = self.x_of(start + s.length)
                if CAM_Y <= y <= CAM_Y + CAM_H:
                    cy = CAM_Y + CAM_H * 0.64
                    for ki, k in enumerate(s.keys):
                        kx = self.x_of(start + k.t)
                        if abs(kx - x) <= DIAMOND + 3 and abs(cy - y) <= DIAMOND + 6:
                            return ("key", si, ki, start)
                    if abs(x - x1) <= 6:
                        return ("edge", si, start)
                start += s.length
        return ("empty",)

    # ---- mouse ----
    def mousePressEvent(self, e):
        self.setFocus()
        if e.button() != Qt.LeftButton:
            return
        hit = self._hit(e.position())
        st = self.studio
        if hit[0] == "key":
            _, si, ki, start = hit
            with st._lock:
                st.deck.selected = (si, ki)
                t = start + st.deck.seq.shots[si].keys[ki].t
            st.seek(t)
            self._drag = ("key", si, ki, start, e.position().x(), False)
            self.selectionChanged.emit()
        elif hit[0] == "edge":
            self._drag = ("edge", hit[1], hit[2], False)
        else:
            if hit[0] == "empty":
                with st._lock:
                    st.deck.selected = None
                self.selectionChanged.emit()
            st.seek(self.t_of(e.position().x()))
            self._drag = ("scrub",)
        self.update()

    def mouseMoveEvent(self, e):
        x = e.position().x()
        if self._drag is None:
            hit = self._hit(e.position())
            self.setCursor(Qt.SizeHorCursor if hit[0] == "edge" else
                           Qt.PointingHandCursor if hit[0] == "key" else Qt.ArrowCursor)
            return
        st = self.studio
        kind = self._drag[0]
        if kind == "scrub":
            st.seek(self.t_of(x))
        elif kind == "key":
            _, si, ki, start, x0, began = self._drag
            if not began and abs(x - x0) < 3:
                return
            with st._lock:
                if not began:
                    st.deck.begin_drag()
                t = round((self.t_of(x) - start) * 10) / 10       # 0.1 s steps
                si, ki = st.deck.move_key(si, ki, max(0.0, t), record=False)
            self._drag = ("key", si, ki, start, x0, True)
            st.seek(start + max(0.0, t))
            self.selectionChanged.emit()
        elif kind == "edge":
            _, si, start, began = self._drag
            with st._lock:
                if not began:
                    st.deck.begin_drag()
                st.deck.set_length(si, round((self.t_of(x) - start) * 10) / 10, record=False)
            self._drag = ("edge", si, start, True)
        self.update()

    def mouseReleaseEvent(self, e):
        self._drag = None
        self.update()

    def mouseDoubleClickEvent(self, e):
        if self._hit(e.position())[0] in ("empty", "ruler"):
            self.fit()

    def wheelEvent(self, e):
        dy = e.angleDelta().y() or e.angleDelta().x()
        if e.modifiers() & Qt.ShiftModifier:
            self.offset = max(0.0, self.offset - dy / 120 * 60 / self.pps)
        else:
            x = e.position().x()
            at = self.t_of(x)
            self.pps = max(4.0, min(600.0, self.pps * (1.18 if dy > 0 else 1 / 1.18)))
            self.offset = max(0.0, at - (x - 12) / self.pps)
        self.update()


class Pad(QWidget):
    """A drag pad: press and drag the knob, it springs back to the middle on
    release. `vertical` pads move up and down only. value(): (x right, y up),
    each -1..1, with a small dead zone in the middle."""

    def __init__(self, caption: str, vertical: bool = False, size: int = 104):
        super().__init__()
        self.caption = caption
        self.vertical = vertical
        self._v = (0.0, 0.0)
        self._held = False
        self.setFixedSize(44 if vertical else size, size + 18)
        self.setFocusPolicy(Qt.NoFocus)
        self.setCursor(Qt.OpenHandCursor)

    def value(self):
        x, y = self._v
        dead = lambda v: 0.0 if abs(v) < 0.08 else (v - math.copysign(0.08, v)) / 0.92
        return dead(x), dead(y)

    def _area(self):
        return QRectF(1, 1, self.width() - 2, self.width() - 2 if not self.vertical else self.height() - 20)

    def _set(self, pos):
        r = self._area()
        c = r.center()
        x = 0.0 if self.vertical else (pos.x() - c.x()) / (r.width() / 2 - 12)
        y = -(pos.y() - c.y()) / (r.height() / 2 - 12)
        n = math.hypot(x, y)
        if n > 1.0:
            x, y = x / n, y / n
        self._v = (x, y)
        self.update()

    def mousePressEvent(self, e):
        if e.button() == Qt.LeftButton:
            self._held = True
            self.setCursor(Qt.ClosedHandCursor)
            self._set(e.position())

    def mouseMoveEvent(self, e):
        if self._held:
            self._set(e.position())

    def mouseReleaseEvent(self, e):
        self._held = False
        self._v = (0.0, 0.0)
        self.setCursor(Qt.OpenHandCursor)
        self.update()

    def paintEvent(self, _):
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        r = self._area()
        p.setPen(QPen(QColor(ui.LINE_HI), 1))
        p.setBrush(QColor(ui.FIELD))
        p.drawRoundedRect(r, r.width() / 2 if not self.vertical else 18, r.width() / 2 if not self.vertical else 18)
        c = r.center()
        p.setPen(QPen(QColor(ui.LINE_HI), 1, Qt.DashLine))
        if not self.vertical:
            p.drawLine(QPointF(c.x(), r.top() + 10), QPointF(c.x(), r.bottom() - 10))
            p.drawLine(QPointF(r.left() + 10, c.y()), QPointF(r.right() - 10, c.y()))
        else:
            p.drawLine(QPointF(c.x(), r.top() + 10), QPointF(c.x(), r.bottom() - 10))
        x, y = self._v
        k = QPointF(c.x() + x * (r.width() / 2 - 12), c.y() - y * (r.height() / 2 - 12))
        p.setPen(Qt.NoPen)
        p.setBrush(QColor(ui.ACCENT) if self._held else QColor(ui.TXT))
        p.drawEllipse(k, 11, 11)
        p.setPen(QColor(ui.MUTED))
        p.setFont(QFont("Segoe UI", 8))
        p.drawText(QRectF(0, self.height() - 16, self.width(), 16), Qt.AlignCenter, self.caption)
        p.end()


MOVE_KEYS = {Qt.Key_W: (1, +1), Qt.Key_S: (1, -1), Qt.Key_D: (0, +1), Qt.Key_A: (0, -1),
             Qt.Key_E: (2, +1), Qt.Key_Q: (2, -1)}
LOOK_KEYS = {Qt.Key_Right: (0, +1), Qt.Key_Left: (0, -1), Qt.Key_Up: (1, +1), Qt.Key_Down: (1, -1)}


class SynthPage(QWidget):
    """Timeline, transport, the selected key, and moving the camera."""

    def __init__(self, studio):
        super().__init__()
        self.studio = studio
        self._shown_sel = object()
        self._building = False
        self._keys_down = set()
        self._steering = False
        self.setFocusPolicy(Qt.StrongFocus)
        self._build()
        self._timer = QTimer(self)
        self._timer.timeout.connect(self._tick)
        self._timer.start(33)
        for keys, fn in (("Space", self._play), ("K", self._key), ("Delete", self._delete),
                         ("Ctrl+Z", self._undo), ("Ctrl+Y", self._redo), ("Ctrl+Shift+Z", self._redo),
                         ("Home", self._stop)):
            sc = QShortcut(QKeySequence(keys), self)
            sc.setContext(Qt.WidgetWithChildrenShortcut)
            sc.activated.connect(fn)

    def showEvent(self, e):
        self.studio.armed = True
        super().showEvent(e)

    # ------------------------------------------------------------ build
    def _build(self):
        outer = QVBoxLayout(self); outer.setContentsMargins(0, 0, 0, 0); outer.setSpacing(0)
        head = QHBoxLayout(); head.setSpacing(8)
        head.addWidget(ui.title("Synthesizer"))
        head.addStretch(1)
        self.nameEdit = QLineEdit("Untitled"); self.nameEdit.setFixedWidth(170)
        self.nameEdit.setStyleSheet(field_css()); self.nameEdit.setToolTip("The sequence's name")
        self.openBox = QComboBox(); self.openBox.setStyleSheet(combo_css()); self.openBox.setFixedWidth(150)
        self.openBox.setToolTip("Open a saved sequence")
        self.openBox.activated.connect(self._open_seq)
        saveBtn = ui.button("Save", "secondary", 32); saveBtn.clicked.connect(self._save_seq)
        newBtn = ui.button("New", "secondary", 32); newBtn.clicked.connect(self._new_seq)
        for wdg in (self.nameEdit, self.openBox, saveBtn, newBtn):
            head.addWidget(wdg)
        outer.addLayout(head)
        outer.addSpacing(4)
        self.msg = ui.label("", 13, ui.MUTED); self.msg.setWordWrap(True); self.msg.setMinimumHeight(20)
        outer.addWidget(self.msg)
        outer.addSpacing(12)

        # transport
        bar = QHBoxLayout(); bar.setSpacing(8)
        self.keyBtn = ui.button("◆  Key", "primary", 44); self.keyBtn.setMinimumWidth(112)
        self.keyBtn.setToolTip("The camera on screen becomes a key at the playhead (K)")
        self.playBtn = ui.button("▶  Play", "secondary", 44); self.playBtn.setMinimumWidth(104)
        self.playBtn.setToolTip("Play / pause (Space)")
        self.stopBtn = ui.button("■  Stop", "secondary", 44); self.stopBtn.setToolTip("Back to the start (Home)")
        self.loopBtn = ui.button("⟲  Loop", "secondary", 44); self.loopBtn.setCheckable(True)
        self.shotBtn = ui.button("+  Shot", "secondary", 44)
        self.shotBtn.setToolTip("Start a new shot after this one; the next Key goes into it")
        self.spaceBox = QComboBox(); self.spaceBox.setStyleSheet(combo_css())
        self.spaceBox.addItem("Stays in the world", "world"); self.spaceBox.addItem("Rides on the car", "car")
        self.spaceBox.setToolTip("New shots: fixed in the world, or riding along with the player's vehicle")
        self.delBtn = ui.button("Delete", "secondary", 44)
        self.delBtn.setToolTip("Delete the selected key, or the shot under the playhead (Delete)")
        undo = ui.button("Undo", "secondary", 44); undo.setToolTip("Undo (Ctrl+Z)")
        redo = ui.button("Redo", "secondary", 44); redo.setToolTip("Redo (Ctrl+Y)")
        self.timeLab = ui.label("00:00.0 / 00:00.0", 14, ui.TXT, 600, ui.MONO)
        for wdg in (self.keyBtn, self.playBtn, self.stopBtn, self.loopBtn):
            bar.addWidget(wdg)
        bar.addSpacing(10)
        for wdg in (self.shotBtn, self.spaceBox, self.delBtn, undo, redo):
            bar.addWidget(wdg)
        bar.addStretch(1)
        bar.addWidget(self.timeLab)
        outer.addLayout(bar)
        outer.addSpacing(12)
        self.keyBtn.clicked.connect(self._key)
        self.playBtn.clicked.connect(self._play)
        self.stopBtn.clicked.connect(self._stop)
        self.loopBtn.toggled.connect(lambda on: self.studio.edit(self.studio.deck.set_loop, on))
        self.shotBtn.clicked.connect(self._add_shot)
        self.spaceBox.currentIndexChanged.connect(
            lambda _: setattr(self.studio, "new_space", self.spaceBox.currentData()))
        self.delBtn.clicked.connect(self._delete)
        undo.clicked.connect(self._undo); redo.clicked.connect(self._redo)

        # timeline
        frame = QFrame(); frame.setObjectName("tl")
        frame.setStyleSheet(f"QFrame#tl{{border:1px solid {ui.LINE};border-radius:10px;background:{ui.SURFACE};}}")
        fl = QVBoxLayout(frame); fl.setContentsMargins(1, 1, 1, 1)
        self.timeline = Timeline(self.studio)
        self.timeline.selectionChanged.connect(self._sync_inspector)
        fl.addWidget(self.timeline)
        outer.addWidget(frame)
        outer.addSpacing(14)

        # below: the selected key | moving the camera
        low = QHBoxLayout(); low.setSpacing(14)
        low.addWidget(self._build_inspector(), 3)
        low.addWidget(self._build_mover(), 2)
        outer.addLayout(low)
        outer.addStretch(1)
        self._reload_lists()

    def _spin(self, lo, hi, dec=2, step=0.1, suffix=""):
        s = QDoubleSpinBox(); s.setRange(lo, hi); s.setDecimals(dec); s.setSingleStep(step)
        s.setSuffix(suffix); s.setStyleSheet(field_css()); s.setKeyboardTracking(False)
        s.setMinimumWidth(76)
        return s

    def _build_inspector(self):
        box = ui.panel()
        lay = QVBoxLayout(box); lay.setContentsMargins(16, 12, 16, 14); lay.setSpacing(8)
        self.inspTitle = ui.caps("No key selected")
        lay.addWidget(self.inspTitle)
        g = QGridLayout(); g.setHorizontalSpacing(8); g.setVerticalSpacing(6)
        self.fT = self._spin(0, 3600, 2, 0.1, " s")
        self.fEase = QComboBox(); self.fEase.setStyleSheet(combo_css())
        for name, val in (("Smooth", "smooth"), ("Straight", "linear"), ("Hold, then cut", "hold")):
            self.fEase.addItem(name, val)
        self.fEase.setToolTip("How the camera leaves this key")
        self.fPos = [self._spin(-1e5, 1e5, 2, 0.1) for _ in range(3)]
        self.fAng = [self._spin(-360, 360, 1, 1.0, "°") for _ in range(3)]
        self.fFov = self._spin(5, 110, 1, 1.0, "°")
        self.posCaps = [ui.label(c, 11, ui.MUTED) for c in ("X", "Y", "Z")]
        g.addWidget(ui.label("Time", 11, ui.MUTED), 0, 0); g.addWidget(self.fT, 0, 1)
        g.addWidget(ui.label("Leaves", 11, ui.MUTED), 0, 2); g.addWidget(self.fEase, 0, 3, 1, 3)
        for i in range(3):
            g.addWidget(self.posCaps[i], 1, i * 2); g.addWidget(self.fPos[i], 1, i * 2 + 1)
        for i, c in enumerate(("Yaw", "Pitch", "Roll")):
            g.addWidget(ui.label(c, 11, ui.MUTED), 2, i * 2); g.addWidget(self.fAng[i], 2, i * 2 + 1)
        g.addWidget(ui.label("FOV", 11, ui.MUTED), 3, 0); g.addWidget(self.fFov, 3, 1)
        self.useCamBtn = ui.button("Use camera on screen", "secondary", 30)
        self.useCamBtn.setToolTip("This key takes the camera now on screen")
        self.useCamBtn.clicked.connect(lambda: (self.studio.recapture_selected(), self._sync_inspector(True)))
        g.addWidget(self.useCamBtn, 3, 2, 1, 4)
        lay.addLayout(g)
        lay.addStretch(1)
        self.fT.valueChanged.connect(lambda v: self._edit_key(t=v))
        self.fEase.activated.connect(lambda _: self._edit_key(ease=self.fEase.currentData()))
        for i in range(3):
            self.fPos[i].valueChanged.connect(lambda _v: self._edit_key(pos=[f.value() for f in self.fPos]))
        for i, n in enumerate(("yaw", "pitch", "roll")):
            self.fAng[i].valueChanged.connect(lambda v, n=n: self._edit_key(**{n: v}))
        self.fFov.valueChanged.connect(lambda v: self._edit_key(fov=v))
        self._sync_inspector(True)
        return box

    def _build_mover(self):
        box = ui.panel()
        lay = QVBoxLayout(box); lay.setContentsMargins(16, 12, 16, 14); lay.setSpacing(8)
        head = QHBoxLayout()
        head.addWidget(ui.caps("Move the camera"))
        head.addStretch(1)
        self.speedBox = QComboBox(); self.speedBox.setStyleSheet(combo_css())
        for name in ("Slow", "Normal", "Fast"):
            self.speedBox.addItem(name, name.lower())
        self.speedBox.setCurrentIndex(1)
        self.speedBox.setToolTip("How fast the camera flies (hold Shift for 3x)")
        self.speedBox.currentIndexChanged.connect(
            lambda _: setattr(self.studio, "speed", self.speedBox.currentData()))
        head.addWidget(ui.label("Speed", 11, ui.MUTED)); head.addWidget(self.speedBox)
        lay.addLayout(head)
        pads = QHBoxLayout(); pads.setSpacing(14)
        self.movePad = Pad("Move · W A S D")
        self.movePad.setToolTip("Drag: forward / back and left / right, along where the camera looks")
        self.risePad = Pad("Up/Dn", vertical=True)
        self.risePad.setToolTip("Drag up or down: the camera rises or sinks (E / Q)")
        self.lookPad = Pad("Look · arrows")
        self.lookPad.setToolTip("Drag: turn left / right and tilt up / down")
        pads.addStretch(1)
        for w in (self.movePad, self.risePad, self.lookPad):
            pads.addWidget(w)
        pads.addStretch(1)
        lay.addLayout(pads)
        row = QHBoxLayout(); row.setSpacing(8)
        self.fromGameBtn = ui.button("From game camera", "secondary", 30)
        self.fromGameBtn.setToolTip("Start again where the game's own camera is")
        self.fromKeyBtn = ui.button("Go to key", "secondary", 30)
        self.fromKeyBtn.setToolTip("Jump to the selected key to adjust it, then press Use camera on screen")
        self.levelBtn = ui.button("Level", "secondary", 30)
        self.levelBtn.setToolTip("Straighten the camera: no tilt, no roll")
        for w in (self.fromGameBtn, self.fromKeyBtn, self.levelBtn):
            row.addWidget(w)
        lay.addLayout(row)
        frow = QHBoxLayout(); frow.setSpacing(8)
        self.zoomOut = ui.button("Wider", "secondary", 28)
        self.zoomIn = ui.button("Closer", "secondary", 28)
        self.zoomOut.setToolTip("Wider (Z)"); self.zoomIn.setToolTip("Closer (X)")
        self.fovLab = ui.label("FOV —", 12, ui.MUTED, 500, ui.MONO)
        frow.addWidget(ui.label("Zoom", 11, ui.MUTED)); frow.addWidget(self.zoomOut); frow.addWidget(self.zoomIn)
        frow.addWidget(self.fovLab); frow.addStretch(1)
        lay.addLayout(frow)
        self.moverInfo = ui.label("", 12, ui.MUTED); self.moverInfo.setWordWrap(True)
        lay.addWidget(self.moverInfo)
        self.fromGameBtn.clicked.connect(self.studio.free_from_game)
        self.fromKeyBtn.clicked.connect(self.studio.free_from_key)
        self.levelBtn.clicked.connect(self.studio.free_level)
        self.zoomOut.clicked.connect(lambda: self._zoom(+5.0))
        self.zoomIn.clicked.connect(lambda: self._zoom(-5.0))
        return box

    def _zoom(self, d):
        info = self.studio.free_info()
        if info is None:
            if not self.studio.free_from_game():
                return
            info = self.studio.free_info()
        self.studio.free_fov(info[3] + d)

    # ---- keyboard flying (held keys) ----
    def keyPressEvent(self, e):
        if e.isAutoRepeat():
            return
        k = e.key()
        if k in MOVE_KEYS or k in LOOK_KEYS or k == Qt.Key_Shift:
            self._keys_down.add(k)
        elif k == Qt.Key_Z:
            self._zoom(+5.0)
        elif k == Qt.Key_X:
            self._zoom(-5.0)
        else:
            super().keyPressEvent(e)

    def keyReleaseEvent(self, e):
        if e.isAutoRepeat():
            return
        self._keys_down.discard(e.key())
        super().keyReleaseEvent(e)

    def focusOutEvent(self, e):
        self._keys_down.clear()
        super().focusOutEvent(e)

    def _steer(self):
        """Pads and held keys -> the Studio's on-screen camera."""
        move, look = [0.0, 0.0, 0.0], [0.0, 0.0]
        for k in self._keys_down:
            if k in MOVE_KEYS:
                i, s_ = MOVE_KEYS[k]; move[i] += s_
            elif k in LOOK_KEYS:
                i, s_ = LOOK_KEYS[k]; look[i] += s_
        mx, my = self.movePad.value()
        move[0] += mx; move[1] += my
        move[2] += self.risePad.value()[1]
        lx, ly = self.lookPad.value()
        look[0] += lx; look[1] += ly
        active = any(abs(v) > 1e-3 for v in move + look)
        if active or self._steering:
            self.studio.steer(move, look, Qt.Key_Shift in self._keys_down)
        self._steering = active

    # ------------------------------------------------------------ actions
    def _key(self):
        self.studio.key()
        self._after_edit()

    def _play(self):
        self.studio.play_toggle()

    def _stop(self):
        self.studio.stop()

    def _add_shot(self):
        self.studio.edit(self.studio.deck.add_shot, self.spaceBox.currentData())
        self._after_edit()

    def _delete(self):
        self.studio.edit(self.studio.deck.delete_selected)
        self._after_edit()

    def _undo(self):
        self.studio.edit(self.studio.deck.undo)
        self._after_edit()

    def _redo(self):
        self.studio.edit(self.studio.deck.redo)
        self._after_edit()

    def _after_edit(self):
        self._sync_inspector(True)
        self.timeline.update()

    def _edit_key(self, **fields):
        if self._building:
            return
        st = self.studio
        with st._lock:
            sel = st.deck.selected
            if sel is None:
                return
            st.deck.update_key(sel[0], sel[1], **fields)
            si, ki = st.deck.selected
            st.seek(st.deck.seq.shot_start(si) + st.deck.seq.shots[si].keys[ki].t)
        self.timeline.update()

    def _save_seq(self):
        name = self.studio.save_sequence(self.nameEdit.text() or "Untitled")
        self.nameEdit.setText(name)
        self._reload_lists()

    def _open_seq(self, idx):
        name = self.openBox.itemData(idx)
        if name and self.studio.load_sequence(name):
            self.nameEdit.setText(self.studio.deck.seq.name)
            self.loopBtn.setChecked(self.studio.deck.seq.loop)
            self.timeline.fit()
            self._after_edit()
        self._reload_lists()

    def _new_seq(self):
        self.studio.new_sequence()
        self.nameEdit.setText("Untitled")
        self.loopBtn.setChecked(False)
        self.timeline.fit()
        self._after_edit()

    # ------------------------------------------------------------ refresh
    def _reload_lists(self):
        self.openBox.blockSignals(True)
        self.openBox.clear()
        self.openBox.addItem("Open…", None)
        for n in synth.list_saved():
            self.openBox.addItem(n, n)
        self.openBox.blockSignals(False)

    def _sync_inspector(self, force=False):
        st = self.studio
        with st._lock:
            sel = st.deck.selected
            key = shot = None
            if sel is not None:
                shot = st.deck.seq.shots[sel[0]]
                key = shot.keys[sel[1]]
                vals = (key.t, key.ease, key.pos, key.angles_deg(), key.fov, shot.space, shot.name)
        if not force and sel == self._shown_sel:
            return
        self._shown_sel = sel
        self._building = True
        try:
            on = key is not None
            for wdg in [self.fT, self.fEase, self.fFov, self.useCamBtn] + self.fPos + self.fAng:
                wdg.setEnabled(on)
            if not on:
                self.inspTitle.setText("NO KEY SELECTED · CLICK A DIAMOND")
                return
            t, ease, pos, ang, fov, space, sname = vals
            self.inspTitle.setText(f"KEY {sel[1] + 1} · {sname.upper()} · "
                                   f"{'WORLD (GTA METRES)' if space == 'world' else 'ON THE CAR (METRES)'}")
            caps_ = ("X", "Y", "Z") if space == "world" else ("Right", "Fwd", "Up")
            for lab, c in zip(self.posCaps, caps_):
                lab.setText(c)
            self.fT.setValue(t)
            self.fEase.setCurrentIndex(max(0, self.fEase.findData(ease)))
            for f, v in zip(self.fPos, pos):
                f.setValue(v)
            for f, v in zip(self.fAng, ang):
                f.setValue(v)
            self.fFov.setValue(fov)
        finally:
            self._building = False

    def _tick(self):
        if not self.isVisible():
            return
        s = self.studio.status()
        self.timeLab.setText(f"{fmt_time(s['playhead'])} / {fmt_time(s['duration'])}")
        self.playBtn.setText("❚❚  Pause" if s["playing"] else "▶  Play")
        if self.loopBtn.isChecked() != s["loop"]:
            self.loopBtn.blockSignals(True); self.loopBtn.setChecked(s["loop"]); self.loopBtn.blockSignals(False)
        self.loopBtn.setStyleSheet(ui.button_style("primary" if s["loop"] else "secondary", 44))
        self.msg.setText(s["message"])
        self._steer()
        info = self.studio.free_info()
        if info is not None:
            (x, y, z), yaw, pitch, fov = info
            self.fovLab.setText(f"FOV {fov:.0f}°")
            self.moverInfo.setText(f"You have the camera · {x:.1f}, {y:.1f}, {z:.1f} · heading "
                                   f"{yaw % 360:.0f}° · tilt {pitch:+.0f}°. Press Key to keep this view; "
                                   "Stop hands it back.")
        else:
            self.fovLab.setText("FOV —")
            self.moverInfo.setText("Drag a pad (or click the timeline, then use W A S D, Q / E and the "
                                   "arrow keys) to fly the camera in game. It starts from the camera on "
                                   "screen. Hold Shift to go faster.")
        self.fromKeyBtn.setEnabled(s["has_selection"])
        self.levelBtn.setEnabled(info is not None)
        if s["playing"]:
            self._sync_inspector()
        self.timeline.update()
