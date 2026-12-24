# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""The Synthesizer's timeline: the camera's clips on the main track, and a
lane for everybody in the scene.

Drag the ruler to move through the scene, a clip to put it elsewhere, its
edges to trim it, a diamond to retime a view. The square between two clips
is their transition. Wheel: sideways; Ctrl + wheel: zoom."""
from __future__ import annotations

import bisect
import math

from PySide6.QtCore import QPointF, QRectF, Qt, Signal
from PySide6.QtGui import QColor, QFont, QPainter, QPainterPath, QPen, QPolygonF
from PySide6.QtWidgets import QSizePolicy, QToolTip, QWidget

from . import desktop as ui
from . import scene
from .widgets import EYE, NO_EYE, curve_line, icon_font, text_font

HEAD = 112                       # the names on the left
RULER, TRACK_Y, TRACK_H = 24, 32, 58
LANE_H, LANE_GAP = 26, 4
LANES_Y = TRACK_Y + TRACK_H + 10
MIN_PPS, MAX_PPS = 2.0, 600.0
SNAP = 7                         # pixels
CLIP, CLIP_ON = "#2a2a30", "#33333a"
KIND_GLYPH = {"prop": "\ue7b8", "ped": "\ue77b", "vehicle": "\ue804"}
TRANSITION_NAME = {scene.CUT: "Cut", scene.GLIDE: "Glide", scene.WHIP: "Whip", scene.ZOOM: "Zoom", scene.FADE: "Fade"}


def clock(t, tenths=True):
    t = max(0.0, t)
    m, s = divmod(t, 60.0)
    return f"{int(m)}:{s:04.1f}" if tenths else f"{int(m)}:{int(s):02d}"


class Timeline(QWidget):
    picked = Signal(object)          # ("clip", id) ("key", id, i) ("join", id) ("actor", id) ("mark", id, i) or None

    def __init__(self, director):
        super().__init__()
        self.d = director
        self.sel = None
        self.pps, self.left, self.top = 70.0, 0.0, 0.0
        self.snap = True
        self.thumbs = {}             # clip id -> QImage
        self.follow = True
        self._drag = self._hover = self._line = None
        self._serial = 0
        self._fitted = False
        self.setMouseTracking(True)
        self.setMinimumHeight(LANES_Y + 2 * (LANE_H + LANE_GAP))
        self.setSizePolicy(QSizePolicy.Expanding, QSizePolicy.Expanding)
        self.setAccessibleName("Timeline")

    # ---------------------------------------------------------- where things are
    def x(self, t):
        return HEAD + 10 + (t - self.left) * self.pps

    def t(self, x):
        return self.left + (x - HEAD - 10) / self.pps

    def room(self):
        return max(50, self.width() - HEAD - 24)

    def lane_y(self, i):
        return LANES_Y + i * (LANE_H + LANE_GAP) - self.top

    def fit(self):
        self.pps = max(MIN_PPS, min(160.0, self.room() / max(4.0, self.d.scene.duration * 1.06)))
        self.left = 0.0
        self.update()

    def zoom(self, factor, at=None):
        x = self.x(self.d.playhead) if at is None else at
        if not HEAD < x < self.width():
            x = HEAD + 10 + self.room() / 2
        t = self.t(x)
        self.pps = max(MIN_PPS, min(MAX_PPS, self.pps * factor))
        self.left = max(0.0, t - (x - HEAD - 10) / self.pps)
        self.update()

    def shown_time(self, game_t):
        """When the timeline is there for the game time an actor's mark has."""
        s = self.d.scene
        if not s.world.slow_game or not s.clips:
            return game_t
        s.game_time(0.0)
        row = s._times
        if game_t >= row[-1]:
            return s.duration + game_t - row[-1]
        i = max(1, bisect.bisect_left(row, game_t))
        a, b = row[i - 1], row[i]
        return (i - 1 + (game_t - a) / max(1e-9, b - a)) / 60.0

    def key_x(self, c, start, k):
        """Where a key shows, or None while it is trimmed away."""
        if not c.cut_in - 1e-6 <= k.t <= c.cut_out + 1e-6:
            return None
        return self.x(start + c.warp().time(k.t - c.cut_in))

    def mark_x(self, a, m):
        """Where an actor's place shows: one from before it comes in sits at its start."""
        t = self.shown_time(m.t)
        return self.x(a.start) + 6 if t <= a.start + 1e-3 else self.x(t)

    def follow_playhead(self):
        x = self.x(self.d.playhead)
        if x > self.width() - 40 or x < HEAD:
            self.left = max(0.0, self.d.playhead - (0.1 * self.room() / self.pps))

    # ---------------------------------------------------------- painting
    def paintEvent(self, _):
        d = self.d
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        w, h = self.width(), self.height()
        p.fillRect(self.rect(), QColor(ui.SIDE))
        with d.lock:
            s = d.scene
            starts = s.starts()
            self._ruler(p, w, h, s.duration)
            p.save()
            p.setClipRect(QRectF(HEAD, LANES_Y - 4, w - HEAD, h - LANES_Y + 4))
            for i, a in enumerate(s.actors):
                y = self.lane_y(i)
                if LANES_Y - LANE_H < y < h:
                    self._lane(p, a, y, s.duration)
            p.restore()
            p.save()
            p.setClipRect(QRectF(HEAD, 0, w - HEAD, h))
            for c, start in zip(s.clips, starts):
                self._clip(p, c, start)
            for c, start in list(zip(s.clips, starts))[1:]:
                self._join(p, c, start)
            if not s.clips:
                r = QRectF(HEAD + 10, TRACK_Y, w - HEAD - 24, TRACK_H)
                p.setPen(QPen(QColor(ui.LINE_HI), 1, Qt.DashLine))
                p.setBrush(Qt.NoBrush)
                p.drawRoundedRect(r, 7, 7)
                p.setPen(QColor(ui.MUTED))
                p.setFont(text_font(12))
                p.drawText(r, Qt.AlignCenter, "Find a view and press K. Move, press K again. That's a camera move.")
            if self._drag and self._drag[0] == "move" and self._drag[3] is not None:
                n = self._drag[3]
                x = self.x(starts[n] if n < len(starts) else s.duration)
                p.fillRect(QRectF(x - 1.5, TRACK_Y - 4, 3, TRACK_H + 8), QColor(ui.TXT))
            if self._line is not None:
                p.setPen(QPen(QColor(ui.MUTED), 1, Qt.DashLine))
                p.drawLine(QPointF(self.x(self._line), RULER), QPointF(self.x(self._line), h))
            x = self.x(d.playhead)
            p.setPen(QPen(QColor(ui.TXT), 1.4))
            p.drawLine(QPointF(x, 12), QPointF(x, h))
            p.setPen(Qt.NoPen)
            p.setBrush(QColor(ui.TXT))
            p.drawPolygon(QPolygonF([QPointF(x - 5.5, 5), QPointF(x + 5.5, 5), QPointF(x + 5.5, 12), QPointF(x, 18),
                                     QPointF(x - 5.5, 12)]))
            p.restore()
            self._heads(p, s, h)

    def _ruler(self, p, w, h, end):
        step = next(v for v in (0.1, 0.2, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 1200) if v * self.pps >= 58)
        p.fillRect(QRectF(HEAD, 0, w - HEAD, RULER), QColor(ui.SIDE))
        x_end = self.x(end)
        if end > 0 and x_end < w:
            p.fillRect(QRectF(max(HEAD, x_end), RULER, w, h), QColor(ui.BG))
        p.setFont(text_font(10))
        i = math.floor(max(0.0, self.left) / step)
        while self.x(i * step) < w:
            x = self.x(i * step)
            if x >= HEAD:
                p.setPen(QColor(ui.FAINT))
                p.drawLine(QPointF(x, RULER - 6), QPointF(x, RULER))
                p.setPen(QColor(ui.MUTED))
                p.drawText(QPointF(x + 4, 15), clock(i * step, step < 1))
            i += 1
        p.setPen(QPen(QColor(ui.LINE), 1))
        p.drawLine(QPointF(0, RULER), QPointF(w, RULER))

    def _clip(self, p, c, start):
        x0, x1 = self.x(start), self.x(start + c.length)
        if x1 < HEAD or x0 > self.width():
            return
        r = QRectF(x0 + 1, TRACK_Y, max(3.0, x1 - x0 - 2), TRACK_H)
        on = self.sel is not None and self.sel[0] in ("clip", "key") and self.sel[1] == c.id
        path = QPainterPath()
        path.addRoundedRect(r, 7, 7)
        p.fillPath(path, QColor(CLIP_ON if on else CLIP))
        p.save()
        p.setClipPath(path, Qt.IntersectClip)
        img = self.thumbs.get(c.id)
        if img is not None and r.width() > 30:
            tw = TRACK_H * img.width() / img.height()
            p.setOpacity(0.55)
            x = r.left()
            while x < r.right() and x < self.width():
                if x + tw > HEAD:
                    p.drawImage(QRectF(x, r.top(), tw, TRACK_H), img)
                x += tw
            p.setOpacity(1.0)
            p.fillRect(QRectF(r.left(), r.top(), r.width(), 20), QColor(14, 14, 16, 150))
            p.fillRect(QRectF(r.left(), r.bottom() - 20, r.width(), 20), QColor(14, 14, 16, 150))
        if not c.warp().flat:
            p.setPen(QPen(QColor(ui.MUTED), 1.2))
            warp, line = c.warp(), QPolygonF()
            area = QRectF(r.left(), r.top() + 18, r.width(), r.height() - 34)
            for q in curve_line(warp.points, QRectF(0, area.top(), 1, area.height()), 60):
                line.append(QPointF(x0 + warp.time(q.x() * warp.span) * self.pps, q.y()))
            p.drawPolyline(line)
        p.setFont(text_font(11, QFont.DemiBold))
        p.setPen(QColor(ui.TXT))
        tx = max(r.left(), HEAD) + 9
        if c.space == "car":
            p.setFont(icon_font(11))
            p.drawText(QPointF(tx, r.top() + 16), "\ue804")
            tx += 17
            p.setFont(text_font(11, QFont.DemiBold))
        p.drawText(QPointF(tx, r.top() + 15), c.name)
        nw = p.fontMetrics().horizontalAdvance(c.name)
        extra = f"{c.length:.1f}s" + ("" if c.warp().flat else "  speed") + (f"  {c.shake.lower()}" if c.shake else "")
        if tx + nw + 80 < r.right():
            p.setPen(QColor(ui.MUTED))
            p.setFont(text_font(11))
            p.drawText(QPointF(tx + nw + 8, r.top() + 15), extra)
        p.restore()
        if on:
            p.setBrush(Qt.NoBrush)
            p.setPen(QPen(QColor(ui.ACCENT), 1.6))
            p.drawRoundedRect(r, 7, 7)
        y = r.bottom() - 10
        for i, k in enumerate(c.keys):
            x = self.key_x(c, start, k)
            if x is None:
                continue
            x = max(r.left() + 7, min(r.right() - 7, x))
            hot = self.sel == ("key", c.id, i)
            size = 5.5 if hot or self._hover == ("key", c.id, i) else 4.3
            p.setPen(QPen(QColor(CLIP), 1))
            p.setBrush(QColor(ui.ACCENT if hot else ui.TXT))
            p.drawPolygon(QPolygonF([QPointF(x, y - size), QPointF(x + size, y), QPointF(x, y + size), QPointF(x - size, y)]))

    def _join(self, p, c, start):
        x, y = self.x(start), TRACK_Y + TRACK_H / 2
        if not HEAD - 10 < x < self.width() + 10:
            return
        on, set_ = self.sel == ("join", c.id), c.into != scene.CUT
        if set_:
            span = self.d.scene.transition_time(self.d.scene.clips.index(c)) * self.pps
            p.fillRect(QRectF(x - span / 2, TRACK_Y + TRACK_H - 3, span, 3), QColor(ui.ACCENT))
        near = self._hover == ("join", c.id)
        if not (set_ or on or near or self.pps > 14):
            return
        r = QRectF(x - 9, y - 9, 18, 18)
        p.setPen(QPen(QColor(ui.ACCENT if on else ui.LINE_HI), 1.2))
        p.setBrush(QColor(ui.TXT if set_ else ui.FIELD))
        p.drawRoundedRect(r, 5, 5)
        ink = QColor(ui.BG if set_ else ui.MUTED)
        p.setPen(Qt.NoPen)
        p.setBrush(ink)                               # two triangles meeting: a transition
        p.drawPolygon(QPolygonF([QPointF(x - 5, y - 4), QPointF(x, y), QPointF(x - 5, y + 4)]))
        p.drawPolygon(QPolygonF([QPointF(x + 5, y - 4), QPointF(x, y), QPointF(x + 5, y + 4)]))

    def _lane(self, p, a, y, end):
        t0 = a.start
        t1 = a.end if a.end is not None else max(end, a.start + 0.5)
        r = QRectF(self.x(t0), y, max(4.0, (t1 - t0) * self.pps), LANE_H)
        on = self.sel is not None and self.sel[0] in ("actor", "mark") and self.sel[1] == a.id
        p.setOpacity(0.4 if a.hidden else 1.0)
        p.setPen(QPen(QColor(ui.ACCENT), 1.4) if on else Qt.NoPen)
        p.setBrush(QColor(CLIP_ON if on else ui.FIELD))
        p.drawRoundedRect(r, 6, 6)
        mid = y + LANE_H / 2
        if a.path:
            x0, x1 = self.x(self.shown_time(a.path_at)), self.x(self.shown_time(a.path_at + a.path[-1][0]))
            p.setPen(QPen(QColor(ui.MUTED), 2))
            p.drawLine(QPointF(x0 + 6, mid), QPointF(max(x0 + 8, x1 - 2), mid))
            p.setFont(text_font(10))
            p.drawText(QPointF(max(x0, HEAD) + 8, y + 10), "recorded")
        elif len(a.marks) > 1:
            xs = [self.x(self.shown_time(m.t)) for m in a.marks]
            p.setPen(QPen(QColor(ui.FAINT), 1.4))
            p.drawLine(QPointF(xs[0], mid), QPointF(xs[-1], mid))
        if not a.path:
            for i, m in enumerate(a.marks):
                x, hot = self.mark_x(a, m), self.sel == ("mark", a.id, i)
                p.setPen(Qt.NoPen)
                p.setBrush(QColor(ui.ACCENT if hot else ui.MUTED))
                p.drawPolygon(QPolygonF([QPointF(x, mid - 5), QPointF(x + 5, mid), QPointF(x, mid + 5), QPointF(x - 5, mid)]))
        p.setFont(text_font(10))
        for act in a.acts:
            x = self.x(max(a.start, self.shown_time(act.t)))
            p.setPen(QColor(ui.TXT))
            p.drawText(QPointF(max(HEAD + 6, x + 14), y + LANE_H - 8), act.name)
        p.setOpacity(1.0)

    def _heads(self, p, s, h):
        p.fillRect(QRectF(0, 0, HEAD, h), QColor(ui.SIDE))
        p.setPen(QPen(QColor(ui.LINE), 1))
        p.drawLine(QPointF(HEAD, 0), QPointF(HEAD, h))
        p.setFont(text_font(12, QFont.DemiBold))
        p.setPen(QColor(ui.TXT))
        p.drawText(QRectF(14, TRACK_Y, HEAD - 20, TRACK_H), Qt.AlignVCenter, "Camera")
        p.save()
        p.setClipRect(QRectF(0, LANES_Y - 4, HEAD, h))
        for i, a in enumerate(s.actors):
            y = self.lane_y(i)
            if not LANES_Y - LANE_H < y < h:
                continue
            on = self.sel is not None and self.sel[0] in ("actor", "mark") and self.sel[1] == a.id
            p.setPen(QColor(ui.TXT if on else ui.MUTED))
            p.setFont(icon_font(12))
            p.drawText(QRectF(13, y, 16, LANE_H), Qt.AlignVCenter, KIND_GLYPH[a.kind])
            p.setFont(text_font(11))
            name = p.fontMetrics().elidedText(a.name, Qt.ElideRight, HEAD - 60)
            p.drawText(QRectF(33, y, HEAD - 56, LANE_H), Qt.AlignVCenter, name)
            if a.hidden or self._hover == ("eye", a.id) or on:
                p.setFont(icon_font(11))
                p.setPen(QColor(ui.FAINT if a.hidden else ui.MUTED))
                p.drawText(QRectF(HEAD - 22, y, 16, LANE_H), Qt.AlignVCenter, NO_EYE if a.hidden else EYE)
        p.restore()

    # ---------------------------------------------------------- the mouse
    def hit(self, pos):
        x, y = pos.x(), pos.y()
        s = self.d.scene
        if y < RULER + 4 and x > HEAD:
            return ("ruler",)
        if y >= LANES_Y - 2:
            i = int((y - LANES_Y + self.top) // (LANE_H + LANE_GAP))
            if not 0 <= i < len(s.actors):
                return None
            a = s.actors[i]
            if x < HEAD:
                return ("eye", a.id) if x > HEAD - 26 else ("actor", a.id)
            if not a.path:
                for n, m in enumerate(a.marks):
                    if abs(self.mark_x(a, m) - x) < 7:
                        return ("mark", a.id, n)
            end = a.end if a.end is not None else max(s.duration, a.start + 0.5)
            if abs(x - self.x(end)) < 6:
                return ("from_to", a.id, "end")
            if abs(x - self.x(a.start)) < 6:
                return ("from_to", a.id, "start")
            return ("actor", a.id)
        if x <= HEAD or not TRACK_Y - 2 <= y <= TRACK_Y + TRACK_H + 2:
            return None
        starts = s.starts()
        for c, start in list(zip(s.clips, starts))[1:]:
            if abs(self.x(start) - x) < 10 and abs(y - TRACK_Y - TRACK_H / 2) < 10:
                return ("join", c.id)
        for c, start in zip(s.clips, starts):
            for n, k in enumerate(c.keys):
                kx = self.key_x(c, start, k)
                if kx is not None and abs(kx - x) < 8 and y > TRACK_Y + TRACK_H - 20:
                    return ("key", c.id, n)
        for c, start in zip(s.clips, starts):
            x0, x1 = self.x(start), self.x(start + c.length)
            if x0 <= x <= x1:
                near = min(7.0, (x1 - x0) / 4)
                if x - x0 < near:
                    return ("edge", c.id, "left")
                if x1 - x < near:
                    return ("edge", c.id, "right")
                return ("clip", c.id)
        return None

    def _snap(self, t, skip=()):
        """t, or a moment close by that matters: a cut, a view, the playhead."""
        self._line = None
        if not self.snap:
            return t
        s = self.d.scene
        spots = [0.0, s.duration] + s.starts()
        if "playhead" not in skip:
            spots.append(self.d.playhead)
        if "keys" not in skip:
            spots += [start + c.warp().time(k.t - c.cut_in) for c, start in zip(s.clips, s.starts())
                      for k in c.keys if c.cut_in <= k.t <= c.cut_out]
        near = min(spots, key=lambda v: abs(v - t))
        if abs(near - t) * self.pps < SNAP:
            self._line = near
            return near
        return t

    def mousePressEvent(self, e):
        if e.button() == Qt.MiddleButton:
            self._drag = ("pan", e.position().x(), self.left)
            return
        if e.button() != Qt.LeftButton:
            return
        got, pos = self.hit(e.position()), e.position()
        d, self._serial = self.d, self._serial + 1
        if got is None or got[0] == "ruler":
            if pos.x() > HEAD:
                self._drag = ("scrub",)
                self._scrub(pos.x())
            if got is None:
                self.picked.emit(None)
            return
        kind = got[0]
        if kind == "eye":
            with d.edit() as s:
                a = s.actor(got[1])
                a.hidden = not a.hidden
        elif kind == "join":
            self.picked.emit(got)
        elif kind == "edge":
            c = d.scene.clip(got[1])
            self.picked.emit(("clip", c.id))
            self._drag = ("edge", c.id, got[2], pos.x(), c.cut_in, c.cut_out, (c.cut_out - c.cut_in) / c.length)
        elif kind == "key":
            self.picked.emit(got)
            self._drag = ("key", got[1], d.scene.clip(got[1]).keys[got[2]], pos.x(), False)
        elif kind == "clip":
            self.picked.emit(got)
            self._drag = ("move", got[1], pos.x(), None)
        elif kind == "mark":
            self.picked.emit(got)
            self._drag = ("mark", got[1], d.scene.actor(got[1]).marks[got[2]], pos.x(), False)
        elif kind == "from_to":
            self.picked.emit(("actor", got[1]))
            self._drag = ("from_to", got[1], got[2])
        elif kind == "actor":
            self.picked.emit(got)
        self.update()

    def _scrub(self, x):
        self.d.seek(self._snap(max(0.0, self.t(max(x, HEAD))), skip=("playhead",)))
        self.update()

    def mouseMoveEvent(self, e):
        pos, g = e.position(), self._drag
        if g is None:
            got = self.hit(pos)
            if got != self._hover:
                self._hover = got
                self.setCursor({"edge": Qt.SizeHorCursor, "from_to": Qt.SizeHorCursor, "ruler": Qt.ArrowCursor,
                                None: Qt.ArrowCursor}.get(got[0] if got else None, Qt.PointingHandCursor))
                self.update()
            return
        d, tag = self.d, ("timeline", self._serial)
        s = d.scene
        if g[0] == "scrub":
            self._scrub(pos.x())
        elif g[0] == "pan":
            self.left = max(0.0, g[2] - (pos.x() - g[1]) / self.pps)
        elif g[0] == "edge":
            c = s.clip(g[1])
            by = (pos.x() - g[3]) / self.pps
            with d.edit(tag):
                if g[2] == "right":
                    end = self._snap(s.start_of(c.id) + (g[5] - g[4]) / g[6] + by, skip=("keys",))
                    s.trim(c, right=g[4] + (end - s.start_of(c.id)) * g[6])
                else:
                    s.trim(c, left=g[4] + by * g[6])
        elif g[0] == "key" and (g[4] or abs(pos.x() - g[3]) > 3):
            c = s.clip(g[1])
            i = next((n for n, k in enumerate(c.keys) if k is g[2]), None)
            if i:                                     # the first one stays the start
                t = self._snap(self.t(pos.x()), skip=("keys",)) - s.start_of(c.id)
                with d.edit(tag):
                    s.move_key(c, g[2], c.cut_in + c.warp().material(max(0.0, t)))
            self._drag = (*g[:4], True)
        elif g[0] == "mark" and (g[4] or abs(pos.x() - g[3]) > 3):
            a = s.actor(g[1])
            t = s.game_time(max(0.0, self._snap(self.t(pos.x()))))
            with d.edit(tag):
                n = a.marks.index(g[2])
                lo = a.marks[n - 1].t + 0.05 if n else 0.0
                hi = a.marks[n + 1].t - 0.05 if n + 1 < len(a.marks) else 3600.0
                g[2].t = max(lo, min(hi, t))
            self._drag = (*g[:4], True)
        elif g[0] == "from_to":
            a, t = s.actor(g[1]), max(0.0, self._snap(self.t(pos.x())))
            with d.edit(tag):
                if g[2] == "start":
                    a.start = min(t, (a.end if a.end is not None else s.duration) - 0.1)
                else:
                    a.end = None if t >= s.duration - 0.02 else max(a.start + 0.1, t)
        elif g[0] == "move":
            n = None
            if abs(pos.x() - g[2]) > 6 and len(s.clips) > 1:
                t, starts, me = self.t(pos.x()), s.starts(), next(i for i, c in enumerate(s.clips) if c.id == g[1])
                n = sum(1 for c, a in zip(s.clips, starts) if t > a + c.length / 2)
                n = None if n in (me, me + 1) else n
            self._drag = (*g[:3], n)
        self.update()

    def mouseReleaseEvent(self, e):
        g, self._drag, self._line = self._drag, None, None
        d = self.d
        if g is None:
            return
        if g[0] == "move":
            if g[3] is not None:
                with d.edit() as s:
                    c = s.clip(g[1])
                    n = s.clips.index(c)
                    s.move_clip(c, g[3] - (1 if g[3] > n else 0))
                d.seek(d.scene.start_of(g[1]))
            elif abs(e.position().x() - g[2]) <= 6:
                d.seek(self.t(e.position().x()))
        elif g[0] == "key" and not g[4]:
            c = d.scene.clip(g[1])
            d.seek(d.scene.start_of(c.id) + c.warp().time(g[2].t - c.cut_in))
        elif g[0] == "mark" and not g[4]:
            d.seek(self.shown_time(g[2].t))
        self.update()

    def leaveEvent(self, _):
        self._hover = None
        self.update()

    def wheelEvent(self, e):
        dy = e.angleDelta().y() or e.angleDelta().x()
        if e.modifiers() & Qt.ControlModifier:
            self.zoom(1.0015 ** dy, e.position().x())
        elif e.position().y() > LANES_Y and not e.modifiers() & Qt.ShiftModifier and self._over():
            self.top = max(0.0, min(self._over(), self.top - dy * 0.3))
        else:
            self.left = max(0.0, min(max(0.0, self.d.scene.duration - 0.5), self.left - dy * 0.6 / self.pps))
        self.update()
        e.accept()

    def _over(self):
        """How far the lanes go past the bottom."""
        return max(0.0, len(self.d.scene.actors) * (LANE_H + LANE_GAP) - (self.height() - LANES_Y))

    def event(self, e):
        if e.type() == e.Type.ToolTip:
            got = self.hit(QPointF(e.pos()))
            s = self.d.scene
            tip = ""
            if got and got[0] == "join":
                tip = f"Transition: {TRANSITION_NAME[s.clip(got[1]).into]}"
            elif got and got[0] == "actor":
                tip = s.actor(got[1]).name
            elif got and got[0] == "eye":
                tip = "Hide or show"
            elif got and got[0] == "key":
                tip = f"View {got[2] + 1}: drag to change when, click to go there"
            QToolTip.showText(e.globalPos(), tip, self)
            return True
        return super().event(e)

    def resizeEvent(self, e):
        super().resizeEvent(e)
        if not self._fitted and self.width() > 300:
            self._fitted = True
            self.fit()
        self.top = min(self.top, self._over())
