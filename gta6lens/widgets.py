# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""Small controls for the Synthesizer, in the app's own look: neutral dark,
one accent, nothing that glows."""
from __future__ import annotations

import math

from PySide6.QtCore import QPointF, QRectF, QSize, Qt, Signal
from PySide6.QtGui import QColor, QFont, QPainter, QPainterPath, QPen, QPolygonF
from PySide6.QtWidgets import (QAbstractButton, QButtonGroup, QComboBox, QDoubleSpinBox, QFrame, QHBoxLayout, QLineEdit,
                               QPushButton, QScrollArea, QSizePolicy, QSlider, QVBoxLayout, QWidget)

from . import curves
from . import desktop as ui

ICONS = "'Segoe Fluent Icons','Segoe MDL2 Assets'"
UNDO, REDO, TRASH, PLAY, PAUSE, STOP = "\ue7a7", "\ue7a6", "\ue74d", "\ue768", "\ue769", "\ue71a"
CUT, SAVE, ADD, MORE, REPEAT, CAMERA = "\ue8c6", "\ue74e", "\ue710", "\ue712", "\ue8ee", "\ue722"
CAR, PEOPLE, GLOBE, SEARCH, FOLDER, VIDEO = "\ue804", "\ue716", "\ue774", "\ue721", "\ue8b7", "\ue714"
EYE, NO_EYE, BOX, START, COPY, FIT, DOWN = "\ue7b3", "\ued1a", "\ue7b8", "\ue892", "\ue8c8", "\ue9a6", "\ue70d"


def icon_font(px) -> QFont:
    f = QFont()
    f.setFamilies(["Segoe Fluent Icons", "Segoe MDL2 Assets"])
    f.setPixelSize(px)
    return f


def text_font(px, weight=QFont.Normal, mono=False) -> QFont:
    f = QFont()
    f.setFamilies(["Cascadia Mono", "Consolas"] if mono else ["Segoe UI Variable Text", "Segoe UI"])
    f.setPixelSize(px)
    f.setWeight(weight)
    return f


def icon_button(glyph, tip, size=32, px=15, checkable=False) -> QPushButton:
    b = QPushButton(glyph)
    b.setToolTip(tip)
    b.setAccessibleName(tip)
    b.setFixedSize(size, size)
    b.setCheckable(checkable)
    b.setCursor(Qt.PointingHandCursor)
    b.setFocusPolicy(Qt.NoFocus)
    b.setStyleSheet(
        f"QPushButton{{color:{ui.TXT};background:transparent;border:0;border-radius:7px;font:{px}px {ICONS};padding:0;}}"
        f"QPushButton:hover{{background:{ui.FIELD};}}"
        f"QPushButton:checked{{color:{ui.ACCENT};}}"
        f"QPushButton:disabled{{color:{ui.FAINT};background:transparent;}}")
    return b


def small_button(text, tip="", primary=False, height=30) -> QPushButton:
    b = QPushButton(text)
    b.setToolTip(tip)
    b.setMinimumHeight(height)
    b.setCursor(Qt.PointingHandCursor)
    b.setFocusPolicy(Qt.NoFocus)
    base = (f"color:#fff;background:{ui.ACCENT};" if primary else f"color:{ui.TXT};background:{ui.FIELD};")
    hover = f"background:{ui.ACCENT_HI};" if primary else f"background:{ui.LINE};"
    b.setStyleSheet(f"QPushButton{{{base}border:0;border-radius:7px;padding:0 12px;font:500 12px {ui.FONT};}}"
                    f"QPushButton:hover{{{hover}}}"
                    f"QPushButton:disabled{{color:{ui.FAINT};background:{ui.SURFACE};}}")
    return b


FIELD_CSS = (f"color:{ui.TXT};background:{ui.FIELD};border:1px solid transparent;border-radius:7px;"
             f"padding:0 9px;font:12px {ui.FONT};selection-background-color:{ui.ACCENT};")


class Combo(QComboBox):
    """A drop-down that never takes the wheel from the page it is on."""

    def __init__(self, items=(), tip=""):
        super().__init__()
        self.setFixedHeight(30)
        self.setToolTip(tip)
        self.setFocusPolicy(Qt.NoFocus)
        self.setSizePolicy(QSizePolicy.Expanding, QSizePolicy.Fixed)
        self.setMinimumContentsLength(6)
        self.setSizeAdjustPolicy(QComboBox.AdjustToMinimumContentsLengthWithIcon)
        self.setStyleSheet(
            f"QComboBox{{{FIELD_CSS}}}QComboBox:hover{{background:{ui.LINE};}}"
            f"QComboBox:disabled{{color:{ui.FAINT};}}"
            "QComboBox::drop-down{border:0;width:20px;}QComboBox::down-arrow{image:none;}"
            f"QComboBox QAbstractItemView{{color:{ui.TXT};background:{ui.FIELD};border:1px solid {ui.LINE_HI};"
            f"selection-background-color:{ui.LINE_HI};selection-color:{ui.TXT};outline:0;padding:4px;}}")
        self.fill(items)

    def fill(self, items):
        self.blockSignals(True)
        self.clear()
        for it in items:
            name, data = it if isinstance(it, tuple) else (it, it)
            self.addItem(name, data)
        self.blockSignals(False)

    def pick(self, data):
        self.blockSignals(True)
        self.setCurrentIndex(max(0, next((i for i in range(self.count()) if self.itemData(i) == data), 0)))
        self.blockSignals(False)

    def wheelEvent(self, e):
        e.ignore()

    def paintEvent(self, e):
        super().paintEvent(e)
        p = QPainter(self)
        p.setFont(icon_font(9))
        p.setPen(QColor(ui.MUTED))
        p.drawText(QRectF(self.width() - 22, 0, 14, self.height()), Qt.AlignCenter, DOWN)


class Number(QDoubleSpinBox):
    def __init__(self, value, lo, hi, suffix="", dec=1, tip=""):
        super().__init__()
        self.setRange(lo, hi)
        self.setDecimals(dec)
        self.setSuffix(suffix)
        self.setValue(value)
        self.setToolTip(tip)
        self.setFixedHeight(30)
        self.setKeyboardTracking(False)
        self.setFocusPolicy(Qt.ClickFocus)
        self.setSingleStep(0.1 if dec else 1)
        self.setStyleSheet(f"QDoubleSpinBox{{{FIELD_CSS}}}QDoubleSpinBox:focus{{border:1px solid {ui.LINE_HI};}}"
                           "QDoubleSpinBox::up-button,QDoubleSpinBox::down-button{width:0;height:0;border:0;}")
        self.lineEdit().setTextMargins(8, 0, 0, 0)
        self.lineEdit().returnPressed.connect(self.clearFocus)

    def wheelEvent(self, e):
        e.ignore()


def text_field(placeholder="", value="") -> QLineEdit:
    f = QLineEdit(value)
    f.setPlaceholderText(placeholder)
    f.setFixedHeight(30)
    f.setFocusPolicy(Qt.ClickFocus)
    f.setStyleSheet(f"QLineEdit{{{FIELD_CSS}}}QLineEdit:focus{{border:1px solid {ui.LINE_HI};}}")
    f.returnPressed.connect(f.clearFocus)
    return f


class Slide(QWidget):
    """A slider with its value next to it."""
    moved = Signal(float)

    def __init__(self, value, lo, hi, show=lambda v: f"{v:.0f}", steps=200, log=False):
        super().__init__()
        self.lo, self.hi, self.steps, self.log, self.show_as = lo, hi, steps, log, show
        lay = QHBoxLayout(self)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(8)
        self.bar = QSlider(Qt.Horizontal)
        self.bar.setRange(0, steps)
        self.bar.setFocusPolicy(Qt.NoFocus)
        self.bar.setFixedHeight(22)
        self.bar.wheelEvent = lambda e: e.ignore()
        self.bar.setStyleSheet(
            f"QSlider::groove:horizontal{{height:3px;background:{ui.LINE_HI};border-radius:1px;}}"
            f"QSlider::sub-page:horizontal{{background:{ui.MUTED};border-radius:1px;}}"
            f"QSlider::handle:horizontal{{background:{ui.TXT};width:12px;height:12px;margin:-5px 0;border-radius:6px;}}"
            f"QSlider:disabled{{}}QSlider::handle:horizontal:disabled{{background:{ui.FAINT};}}")
        self.text = ui.label("", 12, ui.MUTED)
        self.text.setFixedWidth(46)
        self.text.setAlignment(Qt.AlignRight | Qt.AlignVCenter)
        lay.addWidget(self.bar, 1)
        lay.addWidget(self.text)
        self.set(value)
        self.bar.valueChanged.connect(self._moved)

    def value(self):
        k = self.bar.value() / self.steps
        return self.lo * (self.hi / self.lo) ** k if self.log else self.lo + (self.hi - self.lo) * k

    def set(self, v):
        v = max(self.lo, min(self.hi, v))
        k = math.log(v / self.lo) / math.log(self.hi / self.lo) if self.log else (v - self.lo) / (self.hi - self.lo)
        self.bar.blockSignals(True)
        self.bar.setValue(round(k * self.steps))
        self.bar.blockSignals(False)
        self.text.setText(self.show_as(v))

    def _moved(self, _):
        self.text.setText(self.show_as(self.value()))
        self.moved.emit(self.value())


class Switch(QAbstractButton):
    def __init__(self, on=False, tip=""):
        super().__init__()
        self.setCheckable(True)
        self.setChecked(on)
        self.setToolTip(tip)
        self.setCursor(Qt.PointingHandCursor)
        self.setFocusPolicy(Qt.NoFocus)
        self.setFixedSize(32, 18)

    def paintEvent(self, _):
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        p.setPen(Qt.NoPen)
        p.setBrush(QColor(ui.ACCENT if self.isChecked() else ui.LINE_HI))
        p.drawRoundedRect(QRectF(0, 0, 32, 18), 9, 9)
        p.setBrush(QColor("#ffffff" if self.isChecked() else ui.MUTED))
        p.drawEllipse(QRectF(16 if self.isChecked() else 2, 2, 14, 14))


class Segments(QWidget):
    """A row of choices, one of them on."""
    picked = Signal(object)

    def __init__(self, items, value=None, height=28):
        super().__init__()
        lay = QHBoxLayout(self)
        lay.setContentsMargins(2, 2, 2, 2)
        lay.setSpacing(2)
        self.setObjectName("seg")
        self.setAttribute(Qt.WA_StyledBackground)
        self.setStyleSheet(f"QWidget#seg{{background:{ui.FIELD};border-radius:8px;}}")
        self.setFixedHeight(height)
        self.group, self.data = QButtonGroup(self), []
        for name, data in items:
            b = QPushButton(name)
            b.setCheckable(True)
            b.setCursor(Qt.PointingHandCursor)
            b.setFocusPolicy(Qt.NoFocus)
            b.setMinimumWidth(10)
            b.setFixedHeight(height - 4)
            b.setStyleSheet(f"QPushButton{{color:{ui.MUTED};background:transparent;border:0;border-radius:6px;"
                            f"padding:0 6px;font:500 12px {ui.FONT};}}QPushButton:hover{{color:{ui.TXT};}}"
                            f"QPushButton:checked{{color:{ui.TXT};background:{ui.LINE_HI};}}")
            self.group.addButton(b, len(self.data))
            self.data.append(data)
            lay.addWidget(b, 1)
        self.group.idClicked.connect(lambda i: self.picked.emit(self.data[i]))
        self.pick(value)

    def pick(self, value):
        if value in self.data:
            self.group.button(self.data.index(value)).setChecked(True)


class Scroll(QScrollArea):
    """A column that scrolls; .col is its layout."""

    def __init__(self, margins=(14, 12, 14, 14), spacing=8):
        super().__init__()
        self.setWidgetResizable(True)
        self.setFrameShape(QFrame.NoFrame)
        self.setHorizontalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        self.setStyleSheet(ui._scroll_css())
        self.setFocusPolicy(Qt.NoFocus)
        inner = QWidget()
        self.col = QVBoxLayout(inner)
        self.col.setContentsMargins(*margins)
        self.col.setSpacing(spacing)
        self.setWidget(inner)


def row(name, control, stretch=True) -> QWidget:
    w = QWidget()
    lay = QHBoxLayout(w)
    lay.setContentsMargins(0, 0, 0, 0)
    lay.setSpacing(8)
    l = ui.label(name, 12, ui.MUTED)
    l.setFixedWidth(74)
    lay.addWidget(l)
    if stretch:
        lay.addWidget(control, 1)
    else:
        lay.addStretch(1)
        lay.addWidget(control)
    return w


def heading(text) -> QWidget:
    l = ui.label(text, 12, ui.TXT, 600)
    l.setContentsMargins(0, 8, 0, 0)
    return l


def note(text) -> QWidget:
    l = ui.label(text, 12, ui.MUTED)
    l.setWordWrap(True)
    return l


# ---------------------------------------------------------------- speed curves
def curve_line(points, rect: QRectF, n=60) -> QPolygonF:
    """The curve in rect: 10x at the top, 0.1x at the bottom, normal in the middle."""
    out = QPolygonF()
    for i in range(n + 1):
        x = i / n
        y = math.log10(curves.speed_at(points, x))
        out.append(QPointF(rect.left() + x * rect.width(), rect.center().y() - y * rect.height() / 2))
    return out


class CurveButton(QPushButton):
    """A ready-made speed curve, drawn."""

    def __init__(self, name, points):
        super().__init__()
        self.name, self.points = name, points
        self.setCheckable(True)
        self.setFixedHeight(50)
        self.setMinimumWidth(48)
        self.setCursor(Qt.PointingHandCursor)
        self.setFocusPolicy(Qt.NoFocus)
        self.setAccessibleName(name)

    def paintEvent(self, _):
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        on = self.isChecked()
        p.setPen(QPen(QColor(ui.ACCENT), 1) if on else Qt.NoPen)
        p.setBrush(QColor(ui.LINE if self.underMouse() else ui.FIELD))
        p.drawRoundedRect(QRectF(self.rect()).adjusted(0.5, 0.5, -0.5, -0.5), 7, 7)
        p.setPen(QPen(QColor(ui.TXT if on else ui.MUTED), 1.4))
        p.drawPolyline(curve_line(self.points, QRectF(9, 5, self.width() - 18, 26), 40))
        p.setFont(text_font(10))
        p.drawText(QRectF(0, 32, self.width(), 14), Qt.AlignCenter, self.name)


class CurveEditor(QWidget):
    """Drag a point to change the speed there; double-click adds or takes one away."""
    changed = Signal(object)

    def __init__(self, points):
        super().__init__()
        self.points = [tuple(p) for p in points]
        self.at, self._drag = None, None
        self.setFixedHeight(122)
        self.setMouseTracking(True)
        self.setToolTip("Drag a point up to speed up, down to slow down. Double-click adds or removes one.")

    def area(self):
        return QRectF(28, 10, self.width() - 38, self.height() - 20)

    def spot(self, pt):
        a = self.area()
        return QPointF(a.left() + pt[0] * a.width(), a.center().y() - math.log10(pt[1]) * a.height() / 2)

    def value(self, pos):
        a = self.area()
        x = max(0.0, min(1.0, (pos.x() - a.left()) / max(1.0, a.width())))
        y = max(-1.0, min(1.0, (a.center().y() - pos.y()) / (a.height() / 2)))
        v = 10 ** y
        return x, 1.0 if abs(y) < 0.05 else round(v, 2)

    def hit(self, pos):
        return next((i for i, q in enumerate(self.points)
                     if (self.spot(q) - pos).manhattanLength() < 12), None)

    def set(self, points):
        self.points = [tuple(p) for p in points]
        self.update()

    def set_at(self, x):
        if x != self.at:
            self.at = x
            self.update()

    def paintEvent(self, _):
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        p.setPen(Qt.NoPen)
        p.setBrush(QColor(ui.FIELD))
        p.drawRoundedRect(QRectF(self.rect()), 8, 8)
        a = self.area()
        p.setFont(text_font(9))
        for v, name in ((10, "10×"), (1, "1×"), (0.1, "0.1×")):
            y = a.center().y() - math.log10(v) * a.height() / 2
            p.setPen(QPen(QColor(ui.LINE_HI), 1, Qt.SolidLine if v == 1 else Qt.DotLine))
            p.drawLine(QPointF(a.left(), y), QPointF(a.right(), y))
            p.setPen(QColor(ui.MUTED))
            p.drawText(QRectF(2, y - 7, 23, 14), Qt.AlignRight | Qt.AlignVCenter, name)
        if self.at is not None:
            p.setPen(QPen(QColor(ui.MUTED), 1))
            x = a.left() + self.at * a.width()
            p.drawLine(QPointF(x, a.top()), QPointF(x, a.bottom()))
        p.setPen(QPen(QColor(ui.ACCENT), 1.8))
        p.drawPolyline(curve_line(curves.clean(self.points), a, 100))
        for i, q in enumerate(self.points):
            p.setPen(QPen(QColor(ui.ACCENT), 1.6))
            p.setBrush(QColor(ui.ACCENT if i == self._drag else ui.FIELD))
            p.drawEllipse(self.spot(q), 4.5, 4.5)
        if self._drag is not None:
            q = self.points[self._drag]
            s = self.spot(q)
            p.setPen(QColor(ui.TXT))
            p.drawText(QRectF(min(s.x() + 8, self.width() - 40), max(2, s.y() - 16), 36, 14), Qt.AlignLeft, f"{q[1]:g}×")

    def mousePressEvent(self, e):
        self._drag = self.hit(e.position())
        self.update()

    def mouseMoveEvent(self, e):
        if self._drag is None:
            self.setCursor(Qt.PointingHandCursor if self.hit(e.position()) is not None else Qt.ArrowCursor)
            return
        i, (x, v) = self._drag, self.value(e.position())
        if i in (0, len(self.points) - 1):
            x = self.points[i][0]
        else:
            x = max(self.points[i - 1][0] + 0.02, min(self.points[i + 1][0] - 0.02, x))
        self.points[i] = (x, v)
        self.update()
        self.changed.emit(tuple(self.points))

    def mouseReleaseEvent(self, _):
        self._drag = None
        self.update()

    def mouseDoubleClickEvent(self, e):
        i, (x, _) = self.hit(e.position()), self.value(e.position())
        if i is None and 0.02 < x < 0.98:
            self.points = sorted(self.points + [(x, self.value(e.position())[1])])
        elif i not in (None, 0, len(self.points) - 1):
            del self.points[i]
        else:
            return
        self._drag = None
        self.update()
        self.changed.emit(tuple(self.points))


# ---------------------------------------------------------------- the car
class CarMap(QWidget):
    """A car from above with a dot for every place a camera can sit."""
    picked = Signal(str)
    SPOTS = {  # (across, along) in half car widths / lengths, forward is up; which side its name is on
        "Lead": (0, 1.60, -1), "Bumper": (0, 1.05, -1), "Bonnet": (0, 0.68, -1), "Face": (0, 0.36, -1),
        "Driver": (-0.42, 0.04, -1), "Roof": (0, -0.28, -1), "Boot": (0, -0.76, -1), "Rear low": (0, -1.25, -1),
        "Chase": (0, -1.72, -1), "Wheel": (1.3, 0.62, 1), "Window": (1.3, 0.28, 1), "Passenger": (0.42, 0.04, 1),
        "Side": (1.9, -0.40, 1)}
    TIPS = {"Lead": "In front, looking back at the car", "Bumper": "On the front bumper", "Bonnet": "On the bonnet",
            "Face": "Through the windscreen at the driver", "Driver": "From the driver's eyes",
            "Passenger": "From the passenger seat", "Window": "Outside the passenger window",
            "Wheel": "Low at the front wheel", "Side": "Beside the car", "Roof": "On the roof",
            "Boot": "On the boot, over the roof", "Rear low": "Low behind the car", "Chase": "Behind and above"}

    def __init__(self):
        super().__init__()
        self.over = None
        self.setMouseTracking(True)
        self.setFixedHeight(264)
        self.setCursor(Qt.PointingHandCursor)

    def middle(self):
        return self.width() / 2 - 4

    def spot(self, name):
        x, y, _ = self.SPOTS[name]
        return QPointF(self.middle() + x * 30, self.height() / 2 - y * 68)

    def label_rect(self, name):
        s, side = self.spot(name), self.SPOTS[name][2]
        if side < 0:
            return QRectF(6, s.y() - 9, self.middle() - 48, 18)
        x = max(s.x() + 10, self.middle() + 46)
        return QRectF(x, s.y() - 9, self.width() - x - 2, 18)

    def paintEvent(self, _):
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        p.setPen(Qt.NoPen)
        p.setBrush(QColor(ui.FIELD))
        p.drawRoundedRect(QRectF(self.rect()), 9, 9)
        cx, cy = self.middle(), self.height() / 2
        # tyres, body, glass
        p.setBrush(QColor(ui.LINE_HI))
        for sx in (-1, 1):
            for y in (-42, 42):
                p.drawRoundedRect(QRectF(cx + sx * 30 - 4, cy + y - 11, 8, 22), 3, 3)
        body = QPainterPath()
        body.moveTo(cx - 24, cy + 66)
        body.quadTo(cx - 33, cy, cx - 25, cy - 60)
        body.quadTo(cx, cy - 78, cx + 25, cy - 60)
        body.quadTo(cx + 33, cy, cx + 24, cy + 66)
        body.quadTo(cx, cy + 74, cx - 24, cy + 66)
        p.setPen(QPen(QColor(ui.LINE_HI), 1.4))
        p.setBrush(QColor(ui.SURFACE))
        p.drawPath(body)
        glass = QPainterPath()
        glass.moveTo(cx - 22, cy - 14)
        glass.quadTo(cx, cy - 26, cx + 22, cy - 14)
        glass.lineTo(cx + 18, cy + 2)
        glass.quadTo(cx, cy - 6, cx - 18, cy + 2)
        glass.closeSubpath()
        p.setBrush(QColor(ui.LINE))
        p.drawPath(glass)
        p.drawRoundedRect(QRectF(cx - 17, cy + 36, 34, 9), 4, 4)
        for name, (_, _, side) in self.SPOTS.items():
            s, over, r = self.spot(name), name == self.over, self.label_rect(name)
            p.setPen(QPen(QColor(ui.MUTED if over else ui.LINE_HI), 1))
            p.drawLine(QPointF(r.right() + 4 if side < 0 else r.left() - 3, s.y()), QPointF(s.x() + side * 6, s.y()))
            p.setPen(QPen(QColor(ui.ACCENT), 1.6))
            p.setBrush(QColor(ui.ACCENT if over else ui.FIELD))
            p.drawEllipse(s, 4, 4)
            p.setPen(QColor(ui.TXT if over else ui.MUTED))
            p.setFont(text_font(11))
            p.drawText(r, (Qt.AlignRight if side < 0 else Qt.AlignLeft) | Qt.AlignVCenter, name)

    def near(self, pos):
        on = next((n for n in self.SPOTS if self.label_rect(n).contains(pos)), None)
        name = on or min(self.SPOTS, key=lambda n: (self.spot(n) - pos).manhattanLength())
        return name if on or (self.spot(name) - pos).manhattanLength() < 16 else None

    def mouseMoveEvent(self, e):
        over = self.near(e.position())
        if over != self.over:
            self.over = over
            self.setToolTip(self.TIPS.get(over, ""))
            self.update()

    def leaveEvent(self, _):
        self.over = None
        self.update()

    def mousePressEvent(self, e):
        name = self.near(e.position())
        if name:
            self.picked.emit(name)

    def sizeHint(self):
        return QSize(240, 264)
