# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""The Synthesizer page: what you add on the left, the game's picture in the
middle, what you picked on the right, the timeline below.

Keys (while no text field has the cursor):
  W A S D  Q E   fly        Shift / Ctrl   faster / slower    arrows  turn
  Z X            roll       R              level              wheel   zoom
  K  keep this view         Space  play    Home End , .       go there
  Ctrl+B  split    Ctrl+D  copy    Delete    Ctrl+Z / Ctrl+Y    Ctrl+S
"""
from __future__ import annotations

import copy
import gzip
import json
import math
import subprocess
import sys
import threading
import time
from pathlib import Path

import numpy as np
from PySide6.QtCore import (QAbstractListModel, QEvent, QModelIndex, QObject, QPoint, QPointF, QRectF, Qt, QTimer, Signal)
from PySide6.QtGui import QColor, QFont, QImage, QPainter, QPen, QPolygonF
from PySide6.QtWidgets import (QAbstractItemView, QAbstractSpinBox, QApplication, QButtonGroup, QDialog, QFrame,
                               QGridLayout, QHBoxLayout, QLineEdit, QListView, QMenu, QProgressBar, QPushButton,
                               QSplitter, QStackedWidget, QVBoxLayout, QWidget)

from . import camlink, curves, director as dr, export, geom, picture, scene
from . import desktop as ui
from . import widgets as w
from .timeline import TRANSITION_NAME, Timeline, clock

WEATHERS = (("As it is", 0), ("Sunny", 0x614A1F91), ("Clear", 0x36A83D84), ("Clouds", 0x30FDAF5C),
            ("Overcast", 0xBB898D2D), ("Dark clouds", 0x19D4F1D9), ("Mist", 0x5974E8E5), ("Fog", 0xD61BDE01),
            ("Drizzle", 0x995C7F44), ("Shower", 0xE72679D5), ("Rain", 0x54A69840), ("Thunder", 0xB677829F),
            ("Thunderstorm", 0x7C1C4A13), ("Hurricane", 0x320D0951), ("Hail", 0x75A9E268), ("Sandstorm", 0xB17F6111))
TRAFFIC = (("As it is", None), ("Empty streets", 0.0), ("Quiet", 0.3), ("Full", 1.0))
SHAPES = ("16:9", "9:16", "1:1", "4:5", "21:9")
EASES = (("Flow", scene.FLOW), ("Stop", scene.STOP), ("Straight", scene.LINE), ("Hold", scene.HOLD))
EASE_TIPS = "Flow: glides through.  Stop: comes to rest here.  Straight: even speed to the next.  Hold: stays, then jumps."
FLY = {Qt.Key_W: (1, 1), Qt.Key_S: (1, -1), Qt.Key_D: (0, 1), Qt.Key_A: (0, -1), Qt.Key_E: (2, 1), Qt.Key_Q: (2, -1)}
TURN = {Qt.Key_Right: (0, 1), Qt.Key_Left: (0, -1), Qt.Key_Up: (1, 1), Qt.Key_Down: (1, -1),
        Qt.Key_X: (2, 1), Qt.Key_Z: (2, -1)}
HIDDEN_GROUPS = ("Level Design", "Destruction")
_catalog = None


def catalog():
    global _catalog
    if _catalog is None:
        _catalog = json.loads(gzip.decompress((Path(__file__).with_name("data") / "catalog.json.gz").read_bytes()))
    return _catalog


def line() -> QFrame:
    f = QFrame()
    f.setFixedHeight(1)
    f.setStyleSheet(f"background:{ui.LINE};")
    return f


def pane(border="") -> QFrame:
    f = QFrame()
    f.setObjectName("pane")
    f.setStyleSheet(f"QFrame#pane{{background:{ui.SIDE};border:0;{border}}}")
    return f


class Relay(QObject):
    """A result from another thread, handed over on the UI's own."""
    done = Signal(object, object)

    def __init__(self):
        super().__init__()
        self.done.connect(lambda f, r: f(r), Qt.QueuedConnection)

    def run(self, work, then):
        def go():
            try:
                got = work()
            except Exception:
                import traceback
                traceback.print_exc()
                got = None
            try:
                self.done.emit(then, got)
            except RuntimeError:
                pass                                  # the window is gone
        threading.Thread(target=go, daemon=True, name="g6l-editor").start()


# ================================================================= the picture
class Preview(QWidget):
    """The game's picture (or a map of the scene from above). Drag to look
    around, wheel to zoom."""

    SIZE = (960, 540)
    FPS = 60
    came = Signal()                                   # a new picture is there (from the capture's thread)

    def __init__(self, d):
        super().__init__()
        self.d = d
        self.make_picture = picture.WindowPicture
        self.source, self.frame, self.number = None, None, 0
        self.map = False
        self.thirds = False
        self._try_at, self._busy, self._grab = 0.0, False, None
        self._relay = Relay()
        self.came.connect(self._take, Qt.QueuedConnection)
        self.setMinimumSize(360, 210)
        self.setFocusPolicy(Qt.ClickFocus)
        self.setAccessibleName("Preview")
        self.setCursor(Qt.OpenHandCursor)

    # ---- the capture
    def follow(self, wanted: bool):
        """Keeps the capture going while it is needed."""
        if not wanted:
            self.stop()
            return
        if self.source is not None and self.source.alive:
            self._take()
            return
        if self._busy or time.monotonic() < self._try_at:
            return
        self._busy, self._try_at = True, time.monotonic() + 3.0

        def start():
            s = self.make_picture(self.SIZE, (16, 9), self.FPS)
            s.on_frame = self._came
            return s if s.start() else None

        def got(s):
            self._busy = False
            if not self.isVisible() and s is not None:
                s.close()
            else:
                self.source = s
        self._relay.run(start, got)

    def _came(self):
        try:
            self.came.emit()
        except RuntimeError:
            pass                                      # the window is gone

    def _take(self):
        """Shows the newest picture, as soon as it is there."""
        if self.source is None:
            return
        n, frame, _ = self.source.latest()
        if frame is None or n == self.number:
            return
        h, wd = frame.shape[:2]
        self.number, self.frame = n, QImage(frame.data, wd, h, wd * 4, QImage.Format_RGB32)
        self._pixels = frame                          # QImage reads it, it doesn't keep it
        self.update()

    def stop(self):
        s, self.source = self.source, None
        if s is not None:
            s.close()
        if self.frame is not None:
            self.frame, self.number = None, 0
            self.update()

    # ---- painting
    def area(self):
        r = QRectF(self.rect())
        k = min(r.width() / 16, r.height() / 9)
        return QRectF(r.center().x() - 8 * k, r.center().y() - 4.5 * k, 16 * k, 9 * k)

    def paintEvent(self, _):
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        p.setRenderHint(QPainter.SmoothPixmapTransform)
        p.fillRect(self.rect(), QColor(ui.BG))
        a, d = self.area(), self.d
        if self.map or self.frame is None:
            p.fillRect(a, QColor(ui.SURFACE))
            self._map(p, a)
        else:
            p.drawImage(a, self.frame)
            with d.lock:
                dark = d.scene.darkness(d.playhead) if d.showing else 0.0
            if dark > 0.003:
                p.fillRect(a, QColor(0, 0, 0, round(255 * dark)))
            aw, ah = export.shape(d.scene.aspect)
            cut = min(a.width(), a.height() * aw / ah)
            tall = min(a.height(), a.width() * ah / aw)
            shade = QColor(8, 8, 10, 205)
            for r in ((a.left(), a.top(), (a.width() - cut) / 2, a.height()),
                      (a.right() - (a.width() - cut) / 2, a.top(), (a.width() - cut) / 2, a.height()),
                      (a.left(), a.top(), a.width(), (a.height() - tall) / 2),
                      (a.left(), a.bottom() - (a.height() - tall) / 2, a.width(), (a.height() - tall) / 2)):
                if r[2] > 0.5 and r[3] > 0.5:
                    p.fillRect(QRectF(*r), shade)
            if self.thirds:
                p.setPen(QPen(QColor(255, 255, 255, 70), 1))
                f = QRectF(a.center().x() - cut / 2, a.center().y() - tall / 2, cut, tall)
                for k in (1 / 3, 2 / 3):
                    p.drawLine(QPointF(f.left() + f.width() * k, f.top()), QPointF(f.left() + f.width() * k, f.bottom()))
                    p.drawLine(QPointF(f.left(), f.top() + f.height() * k), QPointF(f.right(), f.top() + f.height() * k))
        text = self._status()
        if text:
            p.setFont(w.text_font(12, QFont.DemiBold))
            r = QRectF(a.left() + 12, a.bottom() - 36, p.fontMetrics().horizontalAdvance(text) + 20, 24)
            p.setPen(Qt.NoPen)
            p.setBrush(QColor(14, 14, 16, 190))
            p.drawRoundedRect(r, 6, 6)
            p.setPen(QColor(ui.TXT))
            p.drawText(r, Qt.AlignCenter, text)

    def _status(self):
        d = self.d
        if d.take is not None:
            return f"● Recording {'your drive' if d.take['kind'] == 'vehicle' else 'your walk'}  " \
                   f"{clock(time.perf_counter() - d.take['t0'])}"
        if wait := d.waiting():
            return wait
        if d.free is not None:
            return f"Flying  {d.speed:g} m/s  {d.free['fov']:.0f}°   K keeps this view"
        return ""

    def _map(self, p, a):
        """The scene from above: ways, views, people, where the camera is."""
        d = self.d
        with d.lock:
            s = d.scene
            lines, dots = [], []
            for c in s.clips:
                if c.space != "world":
                    continue
                n = 1 if len(c.keys) == 1 else 40
                pts = [scene.sample_keys(c.keys, c.cut_in + (c.cut_out - c.cut_in) * i / n, c.soft)[0] for i in range(n + 1)]
                lines.append((pts, ui.ACCENT))
                dots += [(k.pos, ui.ACCENT, 3.0, "") for k in c.keys]
            g = s.game_time(d.playhead)
            for m in s.actors:
                if m.path:
                    lines.append(([r[1:4] for r in m.path[::5]], ui.FAINT))
                elif len(m.marks) > 1:
                    end = m.marks[-1].t
                    lines.append(([s.place_of(m, end * i / 30)[0] for i in range(31)], ui.FAINT))
                if not m.hidden:
                    dots.append((s.place_of(m, g)[0], ui.TXT, 3.5, m.name))
            pose = None
            if s.clips:
                pose = s.camera(d.playhead, d.places)
                if pose is not None and pose.space == "car":
                    frame = d.places.car(pose.car, d.playhead)
                    if frame is not None:
                        pose.pos, pose.quat = scene.to_world(frame, pose.pos, pose.quat)
                    else:
                        pose = None
        spots = [q for l, _ in lines for q in l] + [q[0] for q in dots] + ([pose.pos] if pose else [])
        if not spots:
            return
        x0, x1 = min(q[0] for q in spots), max(q[0] for q in spots)
        y0, y1 = min(q[1] for q in spots), max(q[1] for q in spots)
        k = min(a.width() * 0.8 / max(8.0, x1 - x0), a.height() * 0.72 / max(6.0, y1 - y0))
        cx, cy = (x0 + x1) / 2, (y0 + y1) / 2

        def at(q):
            return QPointF(a.center().x() + (q[0] - cx) * k, a.center().y() - (q[1] - cy) * k)
        p.save()
        p.setClipRect(a)
        for pts, col in lines:
            p.setPen(QPen(QColor(col), 1.8, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin))
            p.drawPolyline(QPolygonF([at(q) for q in pts]))
        p.setFont(w.text_font(11))
        for q, col, size, name in dots:
            p.setPen(Qt.NoPen)
            p.setBrush(QColor(col))
            p.drawEllipse(at(q), size, size)
            if name:
                p.setPen(QColor(ui.MUTED))
                p.drawText(at(q) + QPointF(7, 4), name)
        if pose is not None:
            c, f, o = at(pose.pos), geom.q_cols(pose.quat)[1], QPolygonF()
            h = math.atan2(f[1], f[0])
            half = math.atan(math.tan(math.radians(pose.fov) / 2) * 16 / 9)
            o.append(c)
            for q in (h - half, h + half):
                o.append(QPointF(c.x() + math.cos(q) * 44, c.y() - math.sin(q) * 44))
            col = QColor(ui.TXT)
            col.setAlpha(46)
            p.setPen(Qt.NoPen)
            p.setBrush(col)
            p.drawPolygon(o)
            p.setBrush(QColor(ui.TXT))
            p.drawEllipse(c, 4.5, 4.5)
        p.restore()

    # ---- the mouse
    def mousePressEvent(self, e):
        self.setFocus()
        self._grab = e.position()
        self.setCursor(Qt.ClosedHandCursor)

    def mouseMoveEvent(self, e):
        if self._grab is None:
            return
        by, self._grab = e.position() - self._grab, e.position()
        fov = self.d.free["fov"] if self.d.free else 50.0
        k = fov / max(200.0, self.area().height())        # the picture follows the hand
        self.d.look(-by.x() * k, by.y() * k)

    def mouseReleaseEvent(self, _):
        self._grab = None
        self.setCursor(Qt.OpenHandCursor)

    def wheelEvent(self, e):
        self.d.zoom(e.angleDelta().y() / 120.0)
        e.accept()


# ================================================================= the library
class Things(QAbstractListModel):
    def __init__(self):
        super().__init__()
        self.rows = []

    def rowCount(self, _=QModelIndex()):
        return len(self.rows)

    def data(self, i, role=Qt.DisplayRole):
        if i.isValid() and role in (Qt.DisplayRole, Qt.ToolTipRole):
            return self.rows[i.row()][2]
        return None

    def show(self, rows):
        self.beginResetModel()
        self.rows = rows
        self.endResetModel()


class Shelf(QWidget):
    """Props, people or cars: search, a kind, a list, Add."""
    add = Signal(str, str, str)      # kind, model, name
    KEY = {"prop": "props", "ped": "peds", "vehicle": "vehicles"}

    def __init__(self, kind, mine=None, mine_tip=""):
        super().__init__()
        self.kind, self.here = kind, None
        lay = QVBoxLayout(self)
        lay.setContentsMargins(12, 10, 12, 12)
        lay.setSpacing(8)
        self.find = w.text_field("Search")
        self.find.setClearButtonEnabled(True)
        self.find.textChanged.connect(self.refill)
        lay.addWidget(self.find)
        self.groups = w.Combo()
        self.groups.currentIndexChanged.connect(self.refill)
        if kind != "vehicle":
            lay.addWidget(self.groups)
        self.model = Things()
        self.list = QListView()
        self.list.setModel(self.model)
        self.list.setUniformItemSizes(True)
        self.list.setFocusPolicy(Qt.NoFocus)
        self.list.setHorizontalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        self.list.setVerticalScrollMode(QAbstractItemView.ScrollPerPixel)
        self.list.setStyleSheet(
            f"QListView{{color:{ui.TXT};background:transparent;border:0;outline:0;font:12px {ui.FONT};}}"
            f"QListView::item{{padding:6px 8px;border-radius:6px;}}QListView::item:hover{{background:{ui.FIELD};}}"
            f"QListView::item:selected{{background:{ui.LINE_HI};color:{ui.TXT};}}" + ui._scroll_css())
        self.list.doubleClicked.connect(lambda _: self._add())
        self.list.selectionModel().currentChanged.connect(lambda *_: self._ready())
        lay.addWidget(self.list, 1)
        self.count = ui.label("", 11, ui.MUTED)
        self.count.setWordWrap(True)
        lay.addWidget(self.count)
        foot = QHBoxLayout()
        foot.setSpacing(6)
        self.button = w.small_button("Add", "Puts it where the camera looks", primary=True)
        self.button.clicked.connect(self._add)
        foot.addWidget(self.button, 1)
        if mine is not None:
            b = w.small_button(mine[0], mine_tip)
            b.clicked.connect(mine[1])
            foot.addWidget(b, 1)
        lay.addLayout(foot)
        self._filled = False

    def showEvent(self, e):
        super().showEvent(e)
        if not self._filled:
            self._filled = True
            rows = catalog()[self.KEY[self.kind]]
            names = sorted({r[1] for r in rows if r[1] not in HIDDEN_GROUPS})
            self.groups.fill([("Everything", "")] + [(n, n) for n in names])
            if self.kind == "ped":
                self.groups.pick("People")
            self.refill()

    def set_here(self, here):
        """The models this part of the map has (None: not known)."""
        if here != self.here:
            self.here = here
            if self._filled:
                self.refill()

    def refill(self, *_):
        words, group = self.find.text().lower().split(), self.groups.currentData()
        rows = [r for r in catalog()[self.KEY[self.kind]] if r[1] not in HIDDEN_GROUPS and (not group or r[1] == group)]
        rows = [r for r in rows if all(x in r[2].lower() or x in r[1].lower() for x in words)]
        shown = rows if self.here is None else [r for r in rows if int(r[0], 16) in self.here]
        self.model.show(shown)
        away = len(rows) - len(shown)
        self.count.setText(f"{len(shown):,}" + (f"  ·  {away:,} more exist elsewhere on the map" if away else ""))
        self._ready()

    def _ready(self):
        self.button.setEnabled(self.list.currentIndex().isValid())

    def _add(self):
        i = self.list.currentIndex()
        if i.isValid():
            r = self.model.rows[i.row()]
            self.add.emit(self.kind, r[0], r[2])


class Library(QFrame):
    def __init__(self, page):
        super().__init__()
        self.page, self.d = page, page.d
        self.setObjectName("pane")
        self.setStyleSheet(f"QFrame#pane{{background:{ui.SIDE};border-right:1px solid {ui.LINE};}}")
        lay = QVBoxLayout(self)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(0)
        bar = QHBoxLayout()
        bar.setContentsMargins(8, 6, 8, 6)
        bar.setSpacing(2)
        self.pages, self.tabs = QStackedWidget(), QButtonGroup(self)
        for i, (glyph, name) in enumerate(((w.CAMERA, "Shots"), (w.BOX, "Props"), (w.PEOPLE, "People"), (w.CAR, "Cars"),
                                           (w.GLOBE, "World"))):
            b = QPushButton()
            b.setCheckable(True)
            b.setFocusPolicy(Qt.NoFocus)
            b.setCursor(Qt.PointingHandCursor)
            b.setFixedHeight(46)
            b.setMinimumWidth(40)
            b.setAccessibleName(name)
            b.setStyleSheet("QPushButton{border:0;background:transparent;border-radius:8px;}"
                            f"QPushButton:hover{{background:{ui.FIELD};}}")
            inner = QVBoxLayout(b)
            inner.setContentsMargins(0, 5, 0, 4)
            inner.setSpacing(1)
            g, t = ui.label(glyph, 16, ui.MUTED, family=w.ICONS), ui.label(name, 11, ui.MUTED)
            for l in (g, t):
                l.setAlignment(Qt.AlignCenter)
                l.setAttribute(Qt.WA_TransparentForMouseEvents)
                inner.addWidget(l)
            b.toggled.connect(lambda on, g=g, t=t: (
                g.setStyleSheet(f"color:{ui.ACCENT if on else ui.MUTED};font:16px {w.ICONS};background:transparent;"),
                t.setStyleSheet(f"color:{ui.TXT if on else ui.MUTED};font:500 11px {ui.FONT};background:transparent;")))
            self.tabs.addButton(b, i)
            bar.addWidget(b, 1)
        lay.addLayout(bar)
        lay.addWidget(line())
        lay.addWidget(self.pages, 1)
        self.pages.addWidget(self._shots())
        self.shelves = [Shelf("prop"),
                        Shelf("ped", ("Copy me", lambda: page.copy_mine("ped")), "The character you play, as they look now"),
                        Shelf("vehicle", ("Copy my car", lambda: page.copy_mine("vehicle")), "The car you're in, with its paint and parts")]
        for s in self.shelves:
            s.add.connect(page.add_thing)
            self.pages.addWidget(s)
        self.pages.addWidget(self._world())
        self.tabs.idClicked.connect(self.pages.setCurrentIndex)
        self.tabs.button(0).setChecked(True)

    def open(self, i):
        self.tabs.button(i).setChecked(True)
        self.pages.setCurrentIndex(i)

    def _shots(self):
        s = w.Scroll()
        b = w.small_button("New shot from this view", "Starts a new clip with what you see now", height=34)
        b.clicked.connect(self.page.new_shot)
        s.col.addWidget(b)
        s.col.addWidget(w.heading("On a car"))
        self.which = w.Combo([("My car", dr.PLAYER_CAR)])
        s.col.addWidget(self.which)
        s.col.addWidget(w.note("Click where the camera sits. It stays on the car."))
        self.car = w.CarMap()
        self.car.picked.connect(lambda n: self.page.did(self.d.mount_shot(n, self.which.currentData())))
        s.col.addWidget(self.car)
        s.col.addWidget(w.heading("Moves"))
        s.col.addWidget(w.note("Ready-made, from the view you have now."))
        grid = QGridLayout()
        grid.setSpacing(6)
        for i, name in enumerate(dr.MOVES):
            m = w.small_button(name)
            m.clicked.connect(lambda _, n=name: self.page.did(self.d.move_shot(n)))
            grid.addWidget(m, i // 2, i % 2)
        s.col.addLayout(grid)
        s.col.addStretch(1)
        return s

    def _world(self):
        s = w.Scroll()
        s.col.addWidget(w.heading("Time of day"))
        self.time_on = w.Switch(tip="Set the time of day for this scene")
        self.time_on.clicked.connect(lambda on: self._set(clock=round(self.time.value()) if on else None))
        s.col.addWidget(w.row("Set it", self.time_on, stretch=False))
        self.time = w.Slide(12 * 60, 0, 1439, lambda v: f"{int(v) // 60:02d}:{int(v) % 60:02d}", steps=1439)
        self.time.moved.connect(lambda v: self._set(clock=round(v)))
        s.col.addWidget(self.time)
        s.col.addWidget(w.heading("Surroundings"))
        self.weather = w.Combo(WEATHERS)
        self.weather.activated.connect(lambda _: self._set(weather=self.weather.currentData()))
        s.col.addWidget(w.row("Weather", self.weather))
        self.traffic = w.Combo(TRAFFIC)
        self.traffic.activated.connect(lambda _: self._set(traffic=self.traffic.currentData()))
        s.col.addWidget(w.row("Traffic", self.traffic))
        s.col.addWidget(w.heading("Slow motion"))
        self.slow = w.Switch(tip="Where a clip's speed curve is slow, the whole game is slow")
        self.slow.clicked.connect(lambda on: self._set(slow_game=on))
        s.col.addWidget(w.row("Game too", self.slow, stretch=False))
        s.col.addWidget(w.note("On: slow parts of a speed curve slow the whole game down. Off: only the camera."))
        s.col.addWidget(w.heading("Screen"))
        self.clean = w.Switch(True, "Hides the minimap and messages while the Synthesizer has the camera")
        self.clean.clicked.connect(lambda on: setattr(self.d, "clean", on))
        s.col.addWidget(w.row("Hide HUD", self.clean, stretch=False))
        s.col.addStretch(1)
        return s

    def _set(self, **what):
        with self.d.edit("world") as s:
            for k, v in what.items():
                setattr(s.world, k, v)

    def sync(self):
        world, cars = self.d.scene.world, [("My car", dr.PLAYER_CAR)]
        cars += [(a.name, a.id) for a in self.d.scene.actors if a.kind == "vehicle"]
        if [(self.which.itemText(i), self.which.itemData(i)) for i in range(self.which.count())] != cars:
            was = self.which.currentData()
            self.which.fill(cars)
            self.which.pick(was)
        self.time_on.setChecked(world.clock is not None)
        self.time.setEnabled(world.clock is not None)
        if world.clock is not None and not self.time.bar.isSliderDown():
            self.time.set(world.clock)
        self.weather.pick(world.weather)
        self.traffic.pick(world.traffic)
        self.slow.setChecked(world.slow_game)
        self.clean.setChecked(self.d.clean)


# ================================================================= the inspector
class Inspector(w.Scroll):
    """What is picked in the timeline, and everything about it."""

    def __init__(self, page):
        super().__init__(spacing=9)
        self.page, self.d = page, page.d
        self.sel, self._sign, self._live = None, None, []
        self.viewport().setAutoFillBackground(False)

    # ---- keeping up
    def _what(self):
        """(kind, the clip or actor, its key or mark) that is picked, or None once it's gone."""
        if self.sel is None:
            return None
        s, kind = self.d.scene, self.sel[0]
        if kind in ("clip", "key", "join"):
            c = s.clip(self.sel[1])
            if c is None or kind == "key" and self.sel[2] >= len(c.keys) or kind == "join" and s.clips[0] is c:
                return None
            return kind, c, c.keys[self.sel[2]] if kind == "key" else None
        a = s.actor(self.sel[1])
        if a is None or kind == "mark" and self.sel[2] >= len(a.marks):
            return None
        return kind, a, a.marks[self.sel[2]] if kind == "mark" else None

    def _signature(self):
        got = self._what()
        s = self.d.scene
        return None if got is None else json.dumps(
            [self.sel, got[1].__dict__, [(a.id, a.name) for a in s.actors], self.sel[0] in ("clip", "join") and s.clips[0] is got[1]],
            default=lambda o: getattr(o, "__dict__", None) and {k: v for k, v in o.__dict__.items() if k[0] != "_"} or 0)

    def show_for(self, sel):
        self.sel = sel
        self.sync(force=True)

    def sync(self, force=False):
        sign = self._signature()
        if force or sign != self._sign:
            if not force and QApplication.mouseButtons() != Qt.NoButton:
                return                                # a drag: when it's over
            self._sign = sign
            self._build()
        for f in self._live:
            f()

    def change(self, tag=None, **fields):
        """Sets fields of the picked clip / actor (or key / mark), as one undo step."""
        got = self._what()
        if got is None:
            return
        with self.d.edit(tag and (tag, self.sel)):
            for k, v in fields.items():
                setattr(got[2] if got[2] is not None else got[1], k, v)
        self._sign = self._signature()

    # ---- building
    def _build(self):
        self._live = []
        while self.col.count():
            it = self.col.takeAt(0)
            if it.widget():
                it.widget().hide()
                it.widget().deleteLater()
            elif it.layout():
                self._drop(it.layout())
        got = self._what()
        if got is None:
            self._empty()
        else:
            {"clip": self._clip, "key": self._key, "join": self._join, "actor": self._actor, "mark": self._mark}[got[0]](*got[1:])
        self.col.addStretch(1)

    def _drop(self, lay):
        while lay.count():
            it = lay.takeAt(0)
            if it.widget():
                it.widget().hide()
                it.widget().deleteLater()
            elif it.layout():
                self._drop(it.layout())

    def put(self, *widgets):
        for x in widgets:
            self.col.addLayout(x) if isinstance(x, (QHBoxLayout, QGridLayout)) else self.col.addWidget(x)

    def _title(self, name, rename=None, sub=""):
        f = w.text_field("", name)
        f.setStyleSheet(f"QLineEdit{{color:{ui.TXT};background:transparent;border:1px solid transparent;border-radius:7px;"
                        f"padding:0 6px;margin-left:-7px;font:600 15px {ui.DISPLAY};}}"
                        f"QLineEdit:hover,QLineEdit:focus{{background:{ui.FIELD};}}")
        f.setReadOnly(rename is None)
        if rename:
            f.editingFinished.connect(lambda: f.text().strip() and f.text() != name and rename(f.text().strip()))
        self.put(f)
        if sub:
            self.put(w.note(sub))

    def _empty(self):
        self.put(ui.label("Make a camera move", 15, ui.TXT, 600, ui.DISPLAY))
        for i, t in enumerate(("Find a view: drag the picture, fly with W A S D.", "Press K to keep it.",
                               "Move, and press K again.", "Press Space to play it.")):
            r = QHBoxLayout()
            r.setSpacing(10)
            n = ui.label(str(i + 1), 12, ui.ACCENT, 600, ui.MONO)
            n.setFixedWidth(12)
            r.addWidget(n, 0, Qt.AlignTop)
            r.addWidget(w.note(t), 1)
            self.put(r)
        self.put(w.heading("Flying"))
        speed = w.Slide(self.d.speed, 0.3, 80, lambda v: f"{v:.1f} m/s" if v < 10 else f"{v:.0f} m/s", log=True)
        speed.text.setFixedWidth(56)
        speed.moved.connect(self.d.set_speed)
        ramp = w.Slide(self.d.ramp, 0.0, 4.0, lambda v: f"{v:.1f} s")
        ramp.setToolTip("How long until a held key flies at full speed")
        ramp.moved.connect(lambda v: setattr(self.d, "ramp", v))
        self.put(w.row("Speed", speed), w.row("Ramp up", ramp))
        self.put(w.note("Q E down and up  ·  Shift fast, Ctrl slow\nZ X roll, R level  ·  wheel zooms"))

    def _spin(self, name, value, lo, hi, suffix, tag, setter, dec=1, tip=""):
        n = w.Number(value, lo, hi, suffix, dec, tip)
        n.valueChanged.connect(lambda v: self._do(tag, setter, v))
        self.put(w.row(name, n))
        return n

    def _do(self, tag, f, *a):
        with self.d.edit(tag and (tag, self.sel)):
            f(*a)
        self._sign = self._signature()

    def _clip(self, c, _):
        s = self.d.scene
        where = ""
        if c.space == "car":
            a = s.actor(c.car)
            where = f"Rides on {a.name if a else 'my car'}"
        self._title(c.name, lambda v: self.change(name=v[:40]), where)
        length = self._spin("Length", c.length, 0.2, 600, " s", "length", lambda v: s.set_length(c, v), 1,
                            "Makes the move faster or slower")
        self.put(w.heading("Speed"))
        grid = QGridLayout()
        grid.setSpacing(5)
        presets = []
        for i, (name, pts) in enumerate(curves.PRESETS.items()):
            b = w.CurveButton(name, pts)
            b.setChecked(curves.clean(c.speed) == curves.clean(pts))
            grid.addWidget(b, i // 4, i % 4)
            presets.append((b, pts))
        self.put(grid)
        editor = w.CurveEditor(c.speed)

        def speed(pts, tag=None):
            self.change(tag, speed=tuple(tuple(p) for p in pts))
            for b, q in presets:
                b.setChecked(curves.clean(pts) == curves.clean(q))
            length.blockSignals(True)
            length.setValue(c.length)
            length.blockSignals(False)
        for b, pts in presets:
            b.clicked.connect(lambda _, pts=pts: (editor.set(pts), speed(pts)))
        editor.changed.connect(lambda pts: speed(pts, "curve"))
        self.put(editor)

        def at():
            t = self.d.playhead - s.start_of(c.id)
            editor.set_at(c.warp().material(t) / c.warp().span if 0 <= t <= c.length else None)
        self._live.append(at)
        self.put(w.heading("Camera"))
        look = w.Combo([("Where I aimed", None), ("Me", scene.PLAYER)] + [(a.name, a.id) for a in s.actors],
                       "Keeps this in the middle of the picture")
        look.pick(c.look)
        look.activated.connect(lambda _: self.change(look=look.currentData()))
        self.put(w.row("Look at", look))
        shake = w.Combo([("None", "")] + [(n, n) for n in curves.SHAKES])
        shake.pick(c.shake)
        amount = w.Slide(c.shake_amount, 0.05, 2.0, lambda v: f"{v * 100:.0f}%")
        amount.setEnabled(bool(c.shake))
        shake.activated.connect(lambda _: (self.change(shake=shake.currentData()), amount.setEnabled(bool(c.shake))))
        amount.moved.connect(lambda v: self.change("shake", shake_amount=v))
        self.put(w.row("Shake", shake), w.row("Amount", amount))
        if len(c.keys) > 1:
            soft = w.Switch(c.soft, "Starts and ends gently")
            soft.clicked.connect(lambda on: self.change(soft=on))
            self.put(w.row("Soft ends", soft, stretch=False))
        if len(c.keys) > 2:
            b = w.small_button("Even out the pace", "The same speed from view to view")
            b.clicked.connect(lambda: self._do(None, s.even_out, c))
            self.put(b)
        if s.clips[0] is not c:
            self.put(w.heading("Comes in with"))
            self._transition(c)

    def _transition(self, c):
        s = self.d.scene
        seg = w.Segments([(TRANSITION_NAME[k], k) for k in scene.TRANSITIONS], c.into)
        secs = w.Slide(c.into_time or 0.8, 0.1, 4.0, lambda v: f"{v:.1f} s")
        secs.setEnabled(c.into != scene.CUT)

        def pick(kind):
            self._do(None, s.set_transition, c, kind)
            secs.setEnabled(kind != scene.CUT)
            if kind != scene.CUT:
                secs.set(c.into_time)
        seg.picked.connect(pick)
        secs.moved.connect(lambda v: self._do("into", s.set_transition, c, c.into, v))
        self.put(seg, w.row("Takes", secs))

    def _join(self, c, _):
        s = self.d.scene
        a = s.clips[s.clips.index(c) - 1]
        self._title("Transition", None, f"{a.name}  →  {c.name}")
        self._transition(c)
        self.put(w.note("Glide flies from one shot into the next. Whip does it in a snap. Zoom goes through on a long "
                        "lens. Fade goes through black."))
        b = w.small_button("Play it")
        b.clicked.connect(lambda: (self.d.seek(max(0.0, s.start_of(c.id) - max(1.0, c.into_time))), self.d.play()))
        self.put(b)

    def _key(self, c, k):
        n = c.keys.index(k)
        self._title(f"View {n + 1}", None, f"of {c.name}")
        fov = w.Slide(k.fov, 5, 110, lambda v: f"{v:.0f}°")
        fov.moved.connect(lambda v: self.change("fov", fov=v))
        self.put(w.row("Lens", fov))
        ease = w.Segments(EASES, k.ease)
        ease.setToolTip(EASE_TIPS)
        ease.picked.connect(lambda v: self.change(ease=v))
        self.put(ease, w.note(EASE_TIPS.replace("  ", "\n")))
        b = w.small_button("Use the view I have now", "Replaces this view with what's on screen")
        b.clicked.connect(lambda: self.page.replace_view(c, n))
        self.put(b)
        back = w.small_button("Whole clip")
        back.clicked.connect(lambda: self.page.select(("clip", c.id)))
        self.put(back)

    def _actor(self, a, _):
        d, s = self.d, self.d.scene
        self._title(a.name, lambda v: self.change(name=v[:40]))
        state = w.note("")

        def told():
            now = d.actors_now.get(a.id)
            text = ""
            if now is not None and now.state == camlink.LOADING:
                text = "Loading…"
            elif now is not None and now.state == camlink.FAILED:
                text = camlink.ACTOR_ERRORS.get(now.error, "The game didn't take it.")
            if state.text() != text:
                state.setText(text)
                state.setVisible(bool(text))
        state.setVisible(False)
        self._live.append(told)
        self.put(state)
        if not a.path:
            self.put(w.heading("Place"))
            b = w.small_button("Put it where I look", "Moves it to what the camera looks at, at the playhead's time")
            b.clicked.connect(lambda: self.page.place_actor(a, None))
            self.put(b)
            grid = QGridLayout()
            grid.setSpacing(5)
            for i, (name, by, tip) in enumerate((("←", (-1, 0, 0, 0), "Left"), ("↑", (0, 1, 0, 0), "Away"),
                                                 ("↓", (0, -1, 0, 0), "Closer"), ("→", (1, 0, 0, 0), "Right"),
                                                 ("↺", (0, 0, 0, 1), "Turn left"), ("↻", (0, 0, 0, -1), "Turn right"),
                                                 ("Up", (0, 0, 1, 0), "Higher"), ("Down", (0, 0, -1, 0), "Lower"))):
                n = w.small_button(name, tip + " (Shift: further)")
                n.setStyleSheet(n.styleSheet().replace("padding:0 12px", "padding:0"))
                n.setAutoRepeat(True)
                n.clicked.connect(lambda _, by=by: self.page.nudge(a, by))
                grid.addWidget(n, i // 4, i % 4)
            self.put(grid)
            self.put(w.note("To make it move: go to a later moment and place it again."
                            + (f" It has {len(a.marks)} places now." if len(a.marks) > 1 else "")))
        else:
            self.put(w.note("Follows the way you recorded."))
            at = w.Number(a.path_at, 0, 3600, " s", 1)
            at.valueChanged.connect(lambda v: self.change("path", path_at=v))
            self.put(w.row("Starts at", at))
        if a.kind == "ped":
            self.put(w.heading("Does"))
            anims = catalog()["anims"]
            group = w.Combo([("Nothing", "")] + [(g, g) for g in dict.fromkeys(x[0] for x in anims)])
            which = w.Combo()
            now = next((x for x in anims if a.acts and (x[2], x[3]) == (a.acts[-1].dict, a.acts[-1].clip)), None)

            def fill():
                which.fill([(x[1], i) for i, x in enumerate(anims) if x[0] == group.currentData()])
                which.setVisible(bool(group.currentData()))

            def act():
                if not group.currentData():
                    self._do(None, a.acts.clear)
                    return
                x = anims[which.currentData()]
                t = s.game_time(d.playhead) if a.acts and d.playhead > 0.05 else 0.0
                keep = [q for q in a.acts if abs(q.t - t) > 0.08]
                new = scene.Act(t, x[1], x[2], x[3], x[4], x[5])
                self._do(None, lambda: setattr(a, "acts", sorted(keep + [new], key=lambda q: q.t)))
            group.pick(now[0] if now else "")
            fill()
            if now:
                which.pick(anims.index(now))
            group.activated.connect(lambda _: (fill(), act()))
            which.activated.connect(lambda _: act())
            self.put(group, which)
            if len(a.acts) or a.marks:
                self.put(w.note("At another moment, pick something else and they change to it there."))
        self.put(w.heading("Camera"))
        look = w.small_button("Look at it", "The clip at the playhead keeps it in the middle")
        look.clicked.connect(lambda: self.page.look_at(a))
        self.put(look)
        if a.kind == "vehicle":
            m = w.small_button("Put a camera on it")
            m.clicked.connect(lambda: self.page.mount_on(a))
            self.put(m)

    def _mark(self, a, m):
        self._title(f"Place {a.marks.index(m) + 1}", None, f"of {a.name}")
        turn = w.Slide(math.degrees(m.heading) % 360, 0, 360, lambda v: f"{v:.0f}°", steps=360)
        turn.moved.connect(lambda v: self.change("turn", heading=geom.wrap(math.radians(v))))
        self.put(w.row("Faces", turn))
        ease = w.Segments(EASES, m.ease)
        ease.setToolTip(EASE_TIPS)
        ease.picked.connect(lambda v: self.change(ease=v))
        self.put(ease)
        b = w.small_button("Put it where I look")
        b.clicked.connect(lambda: self.page.place_actor(a, m))
        self.put(b)
        back = w.small_button(f"All of {a.name}")
        back.clicked.connect(lambda: self.page.select(("actor", a.id)))
        self.put(back)


# ================================================================= export
class ExportDialog(QDialog):
    KINDS = ((export.VIDEO, "Video", "Plays the scene once and records it, with the game's sound."),
             (export.SMOOTH, "Smooth video", "Frame by frame: perfectly even, whatever your PC does. Slower, no sound."),
             (export.SPHERE, "360° video", "Look around in it, like footage from a 360 camera. Frame by frame, with the game's sound."))

    def __init__(self, page):
        super().__init__(page.window())
        self.page, self.x = page, page.exporter
        self.setWindowTitle("Export")
        self.setFixedWidth(430)
        self.setStyleSheet(f"QDialog{{background:{ui.SIDE};}}")
        lay = QVBoxLayout(self)
        lay.setContentsMargins(22, 20, 22, 20)
        lay.setSpacing(10)
        lay.addWidget(ui.label("Export", 18, ui.TXT, 600, ui.DISPLAY))
        self.cards, self.kind = {}, export.VIDEO
        for kind, name, text in self.KINDS:
            b = QPushButton()
            b.setCheckable(True)
            b.setFocusPolicy(Qt.NoFocus)
            b.setCursor(Qt.PointingHandCursor)
            b.setAccessibleName(name)
            b.setFixedHeight(68)
            b.setStyleSheet(f"QPushButton{{background:{ui.SURFACE};border:1px solid {ui.LINE};border-radius:9px;}}"
                            f"QPushButton:hover{{background:{ui.FIELD};}}QPushButton:checked{{border:1px solid {ui.ACCENT};}}")
            inner = QVBoxLayout(b)
            inner.setContentsMargins(14, 9, 14, 9)
            inner.setSpacing(1)
            for l in (ui.label(name, 13, ui.TXT, 600), w.note(text)):
                l.setAttribute(Qt.WA_TransparentForMouseEvents)
                inner.addWidget(l)
            b.clicked.connect(lambda _, k=kind: self.pick(k))
            self.cards[kind] = b
            lay.addWidget(b)
        self.size = w.Segments([(n, v) for n, v in export.pano.SIZES.items()], 3840)
        self.size_row = w.row("Size", self.size)
        self.level = w.Switch(True, "The horizon stays level, however the camera tilts")
        self.level_row = w.row("Level", self.level, stretch=False)
        self.fps = w.Segments([("24", 24), ("30", 30), ("60", 60)], 30)
        lay.addWidget(self.size_row)
        lay.addWidget(w.row("Frames / s", self.fps))
        lay.addWidget(self.level_row)
        self.hint = w.note("")
        lay.addWidget(self.hint)
        self.bar = QProgressBar()
        self.bar.setRange(0, 1000)
        self.bar.setTextVisible(False)
        self.bar.setFixedHeight(4)
        self.bar.setStyleSheet(f"QProgressBar{{background:{ui.LINE_HI};border:0;border-radius:2px;}}"
                               f"QProgressBar::chunk{{background:{ui.ACCENT};border-radius:2px;}}")
        lay.addWidget(self.bar)
        foot = QHBoxLayout()
        foot.setSpacing(8)
        self.folder = w.small_button("Show in folder", height=34)
        self.folder.clicked.connect(self._folder)
        self.close_button = w.small_button("Close", height=34)
        self.close_button.clicked.connect(self.reject)
        self.go = w.small_button("Export", primary=True, height=34)
        self.go.clicked.connect(self._go)
        foot.addWidget(self.folder)
        foot.addStretch(1)
        foot.addWidget(self.close_button)
        foot.addWidget(self.go)
        lay.addLayout(foot)
        self.pick(self.kind)
        self.timer = QTimer(self)
        self.timer.timeout.connect(self.sync)
        self.timer.start(200)
        self.sync()

    def pick(self, kind):
        self.kind = kind
        for k, b in self.cards.items():
            b.setChecked(k == kind)
        self.size_row.setVisible(kind == export.SPHERE)
        self.level_row.setVisible(kind == export.SPHERE)
        self.sync()

    def _picked(self, seg):
        return seg.data[seg.group.checkedId()]

    def _go(self):
        if self.x.running:
            self.x.cancel()
        else:
            self.x.start(self.kind, self._picked(self.size), self._picked(self.fps), self.level.isChecked())
        self.sync()

    def _folder(self):
        if self.x.result:
            subprocess.Popen(["explorer", "/select,", str(self.x.result)])

    def sync(self):
        x, on = self.x, self.x.running
        for b in (*self.cards.values(), self.size_row, self.fps, self.level_row):
            b.setEnabled(not on)
        self.go.setText("Stop" if on else "Export")
        self.bar.setVisible(on)
        self.bar.setValue(round(x.progress * 1000))
        self.folder.setVisible(bool(x.result) and not on)
        text = x.error or x.message
        if on and x.left is not None:
            text += f"  ·  about {max(1, round(x.left / 60))} min left" if x.left > 90 else f"  ·  {x.left:.0f} s left"
        elif not on and not text and self.kind != export.VIDEO:
            frames = self.page.d.scene.duration * self._picked(self.fps)
            each = 2.2 if self.kind == export.SPHERE else 0.5
            text = f"{frames:.0f} pictures, roughly {max(1, round(frames * each / 60))} min. Keep the game open; you can use " \
                   "other windows, but don't minimise it."
        self.hint.setText(text)
        self.hint.setStyleSheet(f"color:{ui.BAD if x.error else ui.MUTED};font:400 12px {ui.FONT};background:transparent;")

    def reject(self):
        if self.x.running:
            self.x.cancel()
        super().reject()


# ================================================================= the page
class EditorPage(QWidget):
    def __init__(self, d, exporter, connect=None, connected=None):
        super().__init__()
        self.d, self.exporter = d, exporter
        self._connect, self._connected = connect, connected
        self.sel = None
        self._held, self._here, self._here_pid, self._relay = {}, {}, None, Relay()
        self._dialog, self._said, self._said_at, self._name = None, "", 0.0, None
        self.setFocusPolicy(Qt.StrongFocus)
        self.setAttribute(Qt.WA_StyledBackground)
        self.setObjectName("editor")
        self.setStyleSheet(f"QWidget#editor{{background:{ui.BG};}}"
                           f"QToolTip{{color:{ui.TXT};background:{ui.FIELD};border:1px solid {ui.LINE_HI};padding:4px;}}")
        self._build()
        self.timer = QTimer(self)
        self.timer.setTimerType(Qt.PreciseTimer)      # the usual kind comes up to 16 ms late
        self.timer.timeout.connect(self.tick)
        self._slow = 0

    # ---------------------------------------------------------- building
    def _build(self):
        root = QVBoxLayout(self)
        root.setContentsMargins(0, 0, 0, 0)
        root.setSpacing(0)
        root.addLayout(self._top())
        root.addWidget(line())
        split = QSplitter(Qt.Vertical)
        split.setChildrenCollapsible(False)
        split.setHandleWidth(5)
        split.setStyleSheet(f"QSplitter::handle{{background:{ui.BG};}}QSplitter::handle:hover{{background:{ui.LINE_HI};}}")
        upper = QWidget()
        body = QHBoxLayout(upper)
        body.setContentsMargins(0, 0, 0, 0)
        body.setSpacing(0)
        self.library = Library(self)
        self.library.setFixedWidth(272)
        body.addWidget(self.library)
        mid = QVBoxLayout()
        mid.setContentsMargins(12, 12, 12, 8)
        mid.setSpacing(8)
        self.preview = Preview(self.d)
        mid.addWidget(self.preview, 1)
        self.connect_box = self._connect_box()
        mid.addWidget(self.connect_box)
        mid.addLayout(self._transport())
        body.addLayout(mid, 1)
        side = pane(f"border-left:1px solid {ui.LINE};")
        side.setFixedWidth(272)
        sl = QVBoxLayout(side)
        sl.setContentsMargins(0, 0, 0, 0)
        self.inspector = Inspector(self)
        sl.addWidget(self.inspector)
        body.addWidget(side)
        split.addWidget(upper)
        lower = QWidget()
        ll = QVBoxLayout(lower)
        ll.setContentsMargins(0, 0, 0, 0)
        ll.setSpacing(0)
        ll.addWidget(line())
        ll.addLayout(self._tools())
        self.timeline = Timeline(self.d)
        self.timeline.picked.connect(self.select)
        ll.addWidget(self.timeline, 1)
        split.addWidget(lower)
        split.setStretchFactor(0, 1)
        split.setSizes([560, 230])
        root.addWidget(split, 1)
        self.inspector.show_for(None)

    def _top(self):
        top = QHBoxLayout()
        top.setContentsMargins(14, 8, 12, 8)
        top.setSpacing(6)
        self.name = w.text_field("Untitled")
        self.name.setFixedWidth(220)
        self.name.setStyleSheet(f"QLineEdit{{color:{ui.TXT};background:transparent;border:1px solid transparent;"
                                f"border-radius:7px;padding:0 8px;font:600 13px {ui.FONT};}}"
                                f"QLineEdit:hover,QLineEdit:focus{{background:{ui.FIELD};}}")
        self.name.editingFinished.connect(self._rename)
        top.addWidget(self.name)
        self.files = w.small_button("Scenes")
        self.files.clicked.connect(self._files_menu)
        top.addWidget(self.files)
        self.save_button = w.small_button("Save", "Ctrl+S")
        self.save_button.clicked.connect(self.save)
        top.addWidget(self.save_button)
        self.told = ui.label("", 12, ui.MUTED)
        self.told.setMinimumWidth(40)
        top.addSpacing(8)
        top.addWidget(self.told, 1)
        self.shape = w.Combo([(s, s) for s in SHAPES], "The shape of the video")
        self.shape.setFixedWidth(72)
        self.shape.activated.connect(lambda _: self._aspect(self.shape.currentData()))
        top.addWidget(self.shape)
        self.export_button = w.small_button("Export", primary=True)
        self.export_button.clicked.connect(self.open_export)
        top.addWidget(self.export_button)
        return top

    def _connect_box(self):
        box = QFrame()
        box.setObjectName("box")
        box.setStyleSheet(f"QFrame#box{{background:{ui.SURFACE};border:0;border-radius:9px;}}")
        lay = QHBoxLayout(box)
        lay.setContentsMargins(14, 8, 8, 8)
        self.connect_text = ui.label("", 12, ui.MUTED)
        self.connect_text.setWordWrap(True)
        lay.addWidget(self.connect_text, 1)
        self.connect_button = w.small_button("Connect", primary=True)
        self.connect_button.clicked.connect(lambda: self._connect and self._connect())
        lay.addWidget(self.connect_button)
        return box

    def _transport(self):
        t = QHBoxLayout()
        t.setSpacing(4)
        self.time = ui.label("0:00.0", 12, ui.TXT, 500, ui.MONO)
        self.time.setFixedWidth(118)
        t.addWidget(self.time)
        t.addStretch(1)
        self.key_button = w.small_button("Keep view  K", "Keeps what you see as a view of the clip (K)")
        self.key_button.clicked.connect(self.key)
        self.home = w.icon_button(w.START, "To the start (Home)")
        self.home.clicked.connect(lambda: self.d.seek(0.0))
        self.play = w.icon_button(w.PLAY, "Play (Space)", 38, 19)
        self.play.clicked.connect(self.toggle)
        self.loop = w.icon_button(w.REPEAT, "Play it over and over", checkable=True)
        self.loop.clicked.connect(lambda on: setattr(self.d, "loop", on))
        self.take = w.small_button("Record a drive", "Drive or walk in the game; your car (or you) does the same in the scene")
        self.take.clicked.connect(self._take)
        for b in (self.home, self.play, self.loop):
            t.addWidget(b)
        t.addSpacing(6)
        t.addWidget(self.key_button)
        t.addWidget(self.take)
        t.addStretch(1)
        self.who = w.Segments([("Scene", "scene"), ("Phone", "phone"), ("Game", "game")], "game")
        self.who.setToolTip("Who has the camera. Phone: the scene plays while you film it with your phone.")
        self.who.setFixedWidth(172)
        self.who.picked.connect(self._camera_is)
        t.addWidget(self.who)
        return t

    def _tools(self):
        t = QHBoxLayout()
        t.setContentsMargins(12, 4, 12, 4)
        t.setSpacing(2)
        self.undo = w.icon_button(w.UNDO, "Undo (Ctrl+Z)", 28, 13)
        self.undo.clicked.connect(self.d.undo)
        self.redo = w.icon_button(w.REDO, "Redo (Ctrl+Y)", 28, 13)
        self.redo.clicked.connect(self.d.redo)
        self.cut = w.icon_button(w.CUT, "Split at the playhead (Ctrl+B)", 28, 13)
        self.cut.clicked.connect(self.split)
        self.copy = w.icon_button(w.COPY, "Copy (Ctrl+D)", 28, 13)
        self.copy.clicked.connect(self.duplicate)
        self.trash = w.icon_button(w.TRASH, "Delete (Del)", 28, 13)
        self.trash.clicked.connect(self.delete)
        for b in (self.undo, self.redo, self.cut, self.copy, self.trash):
            t.addWidget(b)
        t.addStretch(1)
        self.map_button = w.small_button("Map", "The scene from above instead of the game's picture", height=24)
        self.thirds = w.small_button("Grid", "Lines at a third of the picture", height=24)
        self.snap = w.small_button("Snap", "Things catch on cuts, views and the playhead", height=24)
        for b, on, f in ((self.map_button, False, lambda v: self._see(map=v)), (self.thirds, False, lambda v: self._see(thirds=v)),
                         (self.snap, True, lambda v: setattr(self.timeline, "snap", v))):
            b.setCheckable(True)
            b.setChecked(on)
            b.setStyleSheet(f"QPushButton{{color:{ui.MUTED};background:transparent;border:0;border-radius:6px;padding:0 9px;"
                            f"font:500 12px {ui.FONT};}}QPushButton:hover{{color:{ui.TXT};}}"
                            f"QPushButton:checked{{color:{ui.TXT};background:{ui.FIELD};}}")
            b.clicked.connect(f)
            t.addWidget(b)
        t.addSpacing(6)
        out = w.icon_button("\ue71f", "Zoom out", 28, 13)
        out.clicked.connect(lambda: self.timeline.zoom(1 / 1.4))
        into = w.icon_button("\ue8a3", "Zoom in", 28, 13)
        into.clicked.connect(lambda: self.timeline.zoom(1.4))
        fit = w.icon_button(w.FIT, "Show everything", 28, 13)
        fit.clicked.connect(self.timeline_fit)
        for b in (out, into, fit):
            t.addWidget(b)
        return t

    def _see(self, **what):
        for k, v in what.items():
            setattr(self.preview, k, v)
        self.preview.update()

    def timeline_fit(self):
        self.timeline.fit()

    # ---------------------------------------------------------- showing and hiding
    def showEvent(self, e):
        super().showEvent(e)
        self.d.armed = self.d.in_game = True
        QApplication.instance().installEventFilter(self)
        self.timer.start(16)
        self.setFocus()

    def hideEvent(self, e):
        super().hideEvent(e)
        QApplication.instance().removeEventFilter(self)
        self.timer.stop()
        self.let_go()
        self.preview.stop()
        if not self.exporter.running and not self.d.phone:
            self.d.release()
            self.d.in_game = False                # what the scene put into the world goes

    def tick(self):
        d, link = self.d, self.d._link()
        if self._held and not self.isActiveWindow():
            self.let_go()
        self.preview.follow(link is not None and not self.preview.map and not self.window().isMinimized())
        if self.preview.map or self.preview.frame is None or d.take is not None:
            self.preview.update()
        if d.playing and not self.timeline._drag:
            self.timeline.follow_playhead()
        if d.playing or self._slow % 2 == 0:
            self.timeline.update()
        end = d.scene.duration
        self.time.setText(f"{clock(d.playhead)} <span style='color:{ui.MUTED}'>/ {clock(end)}</span>")
        self.play.setText(w.PAUSE if d.playing and d.take is None else w.PLAY)
        self._thumb()
        self._slow = (self._slow + 1) % 10
        if self._slow == 0:
            self._sync(link)

    def _sync(self, link):
        d, busy = self.d, self.exporter.running
        self.undo.setEnabled(d.can_undo and not busy)
        self.redo.setEnabled(d.can_redo and not busy)
        self.cut.setEnabled(bool(d.scene.clips) and not busy)
        self.copy.setEnabled(self.sel is not None and not busy)
        self.trash.setEnabled(self.sel is not None and not busy)
        self.export_button.setEnabled(bool(d.scene.clips))
        self.save_button.setEnabled(d.dirty)
        self.take.setText("Stop recording" if d.take is not None else "Record a drive")
        self.who.pick("phone" if d.phone else "scene" if d.showing or d.free is not None or d.hold else "game")
        self.shape.pick(d.scene.aspect)
        if self._name != d.scene.name and not self.name.hasFocus():
            self._name = d.scene.name
            self.name.setText("" if d.scene.name == "Untitled" else d.scene.name)
        if d.message and d.message != self._said:
            self._said, self._said_at = d.message, time.monotonic()
            self.told.setText(d.message)
        elif self._said_at and time.monotonic() - self._said_at > 7:
            self._said_at, d.message, self._said = 0.0, "", ""
            self.told.setText("")
        self.library.sync()
        self.inspector.sync()
        if self.sel is not None and self.inspector._what() is None:
            self.select(None)
        ok, text, can = self._connected() if self._connected else (link is not None, "", False)
        ok = ok and link is not None
        self.connect_box.setVisible(not ok)
        if not ok:
            self.connect_text.setText(text or "Start GTA VI to see and film your scene here. You can edit without it.")
            self.connect_button.setVisible(can)
        self._ask_models(link)

    def _ask_models(self, link):
        """Once in a while: which models this part of the map has."""
        if link is None:
            if self._here:
                self._here = {}
                for s in self.library.shelves:
                    s.set_here(None)
            self._here_pid = None
            return
        spot = tuple(link.game.ped_pos)
        was = self._here_pid
        if was is not None and (was[0] is link and math.dist(was[1], spot) < 250 or was[2]):
            return
        shelf = self.library.shelves[0]
        if not shelf.isVisible():
            return
        self._here_pid = (link, spot, True)
        hashes = [int(r[0], 16) for r in catalog()["props"]]

        def got(here):
            self._here_pid = (link, spot, False) if here else None
            if here:
                self._here = here
                shelf.set_here(here)
        self._relay.run(lambda: link.models_here(hashes), got)

    def _thumb(self):
        """A small picture for the clip at the playhead, the first time it is seen."""
        d, f = self.d, self.preview.frame
        if f is None or not d.showing or d.free is not None:
            self._seen = None
            return
        got = d.scene.at(d.playhead)
        if got is None:
            return
        c = d.scene.clips[got[0]]
        if c.id in self.timeline.thumbs:
            return
        now = (c.id, self.preview.number)
        if getattr(self, "_seen", None) is None or self._seen[0] != c.id:
            self._seen = now
        elif now[1] - self._seen[1] > 20:                   # the picture is of this clip by now
            self.timeline.thumbs[c.id] = f.scaledToHeight(116, Qt.SmoothTransformation)

    # ---------------------------------------------------------- what the buttons do
    def select(self, sel):
        self.sel = self.timeline.sel = sel
        self.inspector.show_for(sel)
        self.timeline.update()

    def did(self, clip):
        """A new clip was made (or not: the director said why)."""
        if clip is not None:
            self.select(("clip", clip.id))
            self.timeline.follow_playhead()

    def key(self):
        if self.exporter.running:
            return
        if self.d.key():
            c = self.d.scene.clip(self.d.current)
            self.timeline.thumbs.pop(c.id, None)
            self.select(("clip", c.id))
            self.timeline.follow_playhead()

    def new_shot(self):
        c = self.d.new_shot()
        self.did(c)

    def toggle(self):
        if not self.exporter.running:
            self.d.toggle()

    def add_thing(self, kind, model, name, config=(0, 0)):
        a = self.d.add_actor(kind, model, name, config)
        if a is not None:
            self.select(("actor", a.id))

    def copy_mine(self, kind):
        st, link = self.d.state_now, self.d._link()
        model = 0 if st is None or link is None else st.veh_model if kind == "vehicle" else st.ped_model
        if not model:
            self.d.say("Get in a car first." if kind == "vehicle" and link is not None else "Connect to the game first.")
            return
        known = {r[0]: r[2] for r in catalog()["vehicles" if kind == "vehicle" else "peds"]}
        self.add_thing(kind, f"{model:016x}", known.get(f"{model:016x}", "My car" if kind == "vehicle" else "Me"),
                       (st.veh_config, st.veh_config2) if kind == "vehicle" else (0, 0))

    def place_actor(self, a, mark):
        at = self.d.drop_point()
        if at is None:
            self.d.say("Connect to the game first: things are put where the camera looks.")
            return
        (x, y, z), heading = at
        z += {"ped": 1.0, "vehicle": 0.6, "prop": 0.0}[a.kind]
        with self.d.edit() as s:
            if mark is not None:
                mark.pos = (x, y, z)
            else:
                old = s.place_of(a, s.game_time(self.d.playhead))[1]
                s.mark_actor(a, self.d.playhead, (x, y, z), old)

    def nudge(self, a, by):
        """A step seen from the camera: right, away, up, and a turn."""
        far = 4.0 if QApplication.keyboardModifiers() & Qt.ShiftModifier else 1.0
        link = self.d._link()
        view = link.shown_camera() if link else None
        h = geom.heading_of(geom.q_cols(view[1])[1]) if view else 0.0
        step = 0.25 * far
        with self.d.edit(("nudge", a.id)) as s:
            pos, heading = s.place_of(a, s.game_time(self.d.playhead))
            c, n = math.cos(h), math.sin(h)
            pos = (pos[0] + (c * by[0] - n * by[1]) * step, pos[1] + (n * by[0] + c * by[1]) * step, pos[2] + by[2] * step / 2.5)
            s.mark_actor(a, self.d.playhead if len(a.marks) > 1 else 0.0, pos, geom.wrap(heading + by[3] * math.radians(7.5 * far)))

    def look_at(self, a):
        s = self.d.scene
        got = s.at(self.d.playhead)
        if got is None:
            self.d.say("Add a shot first.")
            return
        with self.d.edit():
            s.clips[got[0]].look = a.id
        self.d.show()
        self.select(("clip", s.clips[got[0]].id))

    def mount_on(self, a):
        self.library.which.pick(a.id)
        self.library.open(0)
        self.library.car.setFocus()
        self.library.pages.widget(0).ensureWidgetVisible(self.library.car)

    def replace_view(self, c, n):
        view = self.d.capture(c.space, c.car)
        if view is not None:
            with self.d.edit():
                k = c.keys[n]
                k.pos, k.quat, k.fov = view
            self.timeline.thumbs.pop(c.id, None)

    def split(self):
        with self.d.edit() as s:
            c = s.split(self.d.playhead)
        if c is None:
            self.d.say("Put the playhead inside a clip to split it.")
        else:
            self.select(("clip", c.id))

    def duplicate(self):
        if self.sel is None:
            return
        got = self.inspector._what()
        if got is None:
            return
        with self.d.edit() as s:
            new = copy.deepcopy(got[1])
            new.id = s.new_id()
            if isinstance(new, scene.Clip):
                s.clips.insert(s.clips.index(got[1]) + 1, new)
                new.into, new.into_time = scene.CUT, 0.0
            else:
                for m in new.marks:
                    m.pos = (m.pos[0] + 1.0, m.pos[1], m.pos[2])
                s.actors.append(new)
        self.select(("clip" if isinstance(new, scene.Clip) else "actor", new.id))

    def delete(self):
        got = self.inspector._what()
        if got is None or self.exporter.running:
            return
        kind, a, part = got
        with self.d.edit() as s:
            if kind == "clip":
                s.remove_clip(a)
            elif kind == "key":
                s.remove_key(a, part)
            elif kind == "join":
                s.set_transition(a, scene.CUT)
            elif kind == "mark" and len(a.marks) > 1:
                a.marks.remove(part)
            else:
                s.remove_actor(a)
        self.select(("clip", a.id) if kind == "key" and s.clip(a.id) else None)

    def _take(self):
        if self.d.take is not None:
            a = self.d.stop_take()
            if a is not None:
                self.select(("actor", a.id))
        else:
            self.d.start_take()

    def _camera_is(self, who):
        d = self.d
        d.phone = who == "phone"
        if who == "scene" and d.scene.clips:
            d.show()
        elif who == "scene":
            d.fly()
        else:
            d.release()

    def _aspect(self, v):
        with self.d.edit() as s:
            s.aspect = v
        self.preview.update()

    # ---- files
    def _rename(self):
        name = scene.safe_name(self.name.text())
        if name != self.d.scene.name:
            with self.d.edit() as s:
                s.name = name
            self.d.file = None
            self._name = None

    def save(self):
        self._rename()
        self.d.save()

    def _files_menu(self):
        m = QMenu(self)
        m.setStyleSheet(f"QMenu{{color:{ui.TXT};background:{ui.FIELD};border:1px solid {ui.LINE_HI};padding:5px;"
                        f"font:12px {ui.FONT};}}QMenu::item{{padding:6px 22px 6px 12px;border-radius:5px;}}"
                        f"QMenu::item:selected{{background:{ui.LINE_HI};}}QMenu::item:disabled{{color:{ui.MUTED};}}"
                        f"QMenu::separator{{height:1px;background:{ui.LINE_HI};margin:4px 8px;}}")
        m.addAction("New scene", self.new)
        files = scene.saved()[:15]
        if files:
            m.addSeparator()
        for f in files:
            m.addAction(f.stem, lambda f=f: self.open_file(f))
        m.exec(self.files.mapToGlobal(QPoint(0, self.files.height() + 4)))

    def _keep(self):
        """Unsaved work is saved under its name before another scene comes."""
        d = self.d
        if d.dirty and (d.scene.clips or d.scene.actors):
            if d.file is None and any(f.stem == scene.safe_name(d.scene.name) for f in scene.saved()):
                n = 2
                while (scene.folder() / f"{scene.safe_name(d.scene.name)} {n}.json").exists():
                    n += 1
                d.scene.name = f"{d.scene.name} {n}"
            d.save()

    def new(self):
        self._keep()
        self.d.new()
        self._fresh()

    def open_file(self, path):
        self._keep()
        if self.d.open(path):
            self._fresh()

    def _fresh(self):
        self.timeline.thumbs.clear()
        self.select(None)
        self.timeline_fit()

    def open_export(self):
        self.let_go()
        if self._dialog is None:
            self._dialog = ExportDialog(self)
        self._dialog.show()
        self._dialog.raise_()

    # ---------------------------------------------------------- the keyboard
    def let_go(self):
        """No key is held any more (another window, a text field, another page)."""
        self._held.clear()
        self.d.steer((0.0, 0.0, 0.0))

    def _typing(self):
        f = QApplication.focusWidget()
        return isinstance(f, (QLineEdit, QAbstractSpinBox)) or QApplication.activePopupWidget() is not None

    def eventFilter(self, obj, e):
        kind = e.type()
        if kind in (QEvent.ApplicationDeactivate, QEvent.WindowDeactivate):
            self.let_go()
        elif kind == QEvent.MouseButtonPress and self._typing() and isinstance(obj, QWidget) \
                and self.isAncestorOf(obj) and not isinstance(obj, (QLineEdit, QAbstractSpinBox)):
            QApplication.focusWidget().clearFocus()          # a click elsewhere ends typing
        elif kind in (QEvent.KeyPress, QEvent.KeyRelease) and isinstance(obj, QWidget) and obj.window() is self.window():
            if self._typing():
                if self._held:
                    self.let_go()
                return False
            return self._press(e) if kind == QEvent.KeyPress else self._release(e)
        return False

    def _press(self, e):
        k, ctrl = e.key(), bool(e.modifiers() & Qt.ControlModifier)
        if self.exporter.running:
            return k in FLY or k in TURN or k == Qt.Key_Space
        if ctrl and k not in self._held:
            f = {Qt.Key_Z: self.d.redo if e.modifiers() & Qt.ShiftModifier else self.d.undo, Qt.Key_Y: self.d.redo,
                 Qt.Key_B: self.split, Qt.Key_D: self.duplicate, Qt.Key_S: self.save}.get(k)
            if f is not None:
                if not e.isAutoRepeat() or k in (Qt.Key_Z, Qt.Key_Y):
                    f()
                return True
        if k in FLY or k in TURN or k in (Qt.Key_Shift, Qt.Key_Control):
            if not e.isAutoRepeat():
                self._held[k] = True
                self._steer()
            return True
        if e.isAutoRepeat() and k not in (Qt.Key_Comma, Qt.Key_Period):
            return k == Qt.Key_Space
        f = {Qt.Key_Space: self.toggle, Qt.Key_K: self.key, Qt.Key_Delete: self.delete, Qt.Key_Backspace: self.delete,
             Qt.Key_Home: lambda: self.d.seek(0.0), Qt.Key_End: lambda: self.d.seek(self.d.scene.duration),
             Qt.Key_Comma: lambda: self.d.seek(self.d.playhead - 1 / 30),
             Qt.Key_Period: lambda: self.d.seek(self.d.playhead + 1 / 30), Qt.Key_R: self.d.level,
             Qt.Key_Escape: lambda: self.select(None)}.get(k)
        if f is None:
            return False
        f()
        return True

    def _release(self, e):
        k = e.key()
        if e.isAutoRepeat() or k not in self._held:
            return False
        del self._held[k]
        self._steer()
        return True

    def _steer(self):
        move, turn = [0.0] * 3, [0.0] * 3
        for keys, out in ((FLY, move), (TURN, turn)):
            for k, (i, v) in keys.items():
                if k in self._held:
                    out[i] += v
        pace = (4.0 if Qt.Key_Shift in self._held else 1.0) * (0.25 if Qt.Key_Control in self._held else 1.0)
        self.d.steer(move, turn, pace)
