# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""Speed curves and easing for the Synthesizer.

A speed curve says how fast a clip plays along its own material: points
(x, v), x from 0 (the clip's start) to 1 (its end), v the speed (1 normal,
0.1 to 10), eased from point to point. Slow parts take longer, so the curve
also sets how long the clip lasts: `Warp` holds both directions.
"""
from __future__ import annotations

import bisect
import math

V_MIN, V_MAX = 0.1, 10.0
FLAT = ((0.0, 1.0), (1.0, 1.0))

# The shapes people know from phone editors.
PRESETS = {
    "Normal": FLAT,
    "Montage": ((0.0, 0.6), (0.2, 3.5), (0.45, 0.4), (0.55, 0.4), (0.8, 3.5), (1.0, 0.6)),
    "Hero": ((0.0, 3.0), (0.3, 2.2), (0.45, 0.35), (0.62, 0.35), (0.78, 2.2), (1.0, 3.0)),
    "Bullet": ((0.0, 4.0), (0.35, 4.0), (0.45, 0.25), (0.6, 0.25), (0.7, 4.0), (1.0, 4.0)),
    "Ramp up": ((0.0, 0.4), (0.4, 0.6), (1.0, 3.0)),
    "Ramp down": ((0.0, 3.0), (0.6, 0.6), (1.0, 0.4)),
    "Jump": ((0.0, 0.8), (0.4, 0.8), (0.5, 5.0), (0.6, 0.8), (1.0, 0.8)),
}


def smooth(k: float) -> float:
    k = max(0.0, min(1.0, k))
    return k * k * (3.0 - 2.0 * k)


def smoother(k: float) -> float:
    k = max(0.0, min(1.0, k))
    return k * k * k * (k * (k * 6.0 - 15.0) + 10.0)


def clean(points) -> tuple:
    """Points sorted, inside the limits, with a first at 0 and a last at 1."""
    pts = sorted((max(0.0, min(1.0, float(x))), max(V_MIN, min(V_MAX, float(v)))) for x, v in points)
    if not pts:
        return FLAT
    out = [(0.0, pts[0][1])]
    for x, v in pts:
        if x - out[-1][0] > 1e-4:
            out.append((x, v))
        else:
            out[-1] = (out[-1][0], v)
    if out[-1][0] < 1.0:
        out.append((1.0, out[-1][1]))
    return tuple(out)


def speed_at(points, x: float) -> float:
    """The speed at x, eased between points on a logarithmic scale (2x and
    half speed are the same step away from normal)."""
    if x <= points[0][0]:
        return points[0][1]
    for (x0, v0), (x1, v1) in zip(points, points[1:]):
        if x <= x1:
            k = smooth((x - x0) / max(1e-9, x1 - x0))
            return math.exp(math.log(v0) + (math.log(v1) - math.log(v0)) * k)
    return points[-1][1]


def part(points, a: float, b: float) -> tuple:
    """The curve of the piece a..b (a clip that was split), stretched to 0..1."""
    if b - a < 1e-6:
        return FLAT
    inside = [(x, v) for x, v in points if a < x < b]
    pts = [(a, speed_at(points, a))] + inside + [(b, speed_at(points, b))]
    return clean([((x - a) / (b - a), v) for x, v in pts])


class Warp:
    """A clip's material (span seconds) played along a speed curve."""
    STEPS = 240

    def __init__(self, points, span: float):
        self.points = clean(points)
        self.span = max(1e-3, float(span))
        self.flat = all(abs(v - self.points[0][1]) < 1e-6 for _, v in self.points)
        if self.flat:
            self.length = self.span / self.points[0][1]
            return
        n = self.STEPS
        slow = [1.0 / speed_at(self.points, i / n) for i in range(n + 1)]
        t = [0.0]
        for i in range(n):
            t.append(t[-1] + (slow[i] + slow[i + 1]) / 2 * self.span / n)
        self._t = t
        self.length = t[-1]

    def material(self, t: float) -> float:
        """How far into the material the clip is after t seconds."""
        if self.flat:
            return t * self.points[0][1]
        if t <= 0.0:
            return t * self.points[0][1]
        if t >= self.length:
            return self.span + (t - self.length) * self.points[-1][1]
        i = min(self.STEPS - 1, bisect.bisect_right(self._t, t) - 1)
        k = (t - self._t[i]) / max(1e-12, self._t[i + 1] - self._t[i])
        return (i + k) / self.STEPS * self.span

    def time(self, s: float) -> float:
        """The other way: when the clip reaches s seconds of its material."""
        if self.flat:
            return s / self.points[0][1]
        x = max(0.0, min(1.0, s / self.span)) * self.STEPS
        i = min(self.STEPS - 1, int(x))
        return self._t[i] + (self._t[i + 1] - self._t[i]) * (x - i)

    def speed(self, t: float) -> float:
        return speed_at(self.points, max(0.0, min(1.0, self.material(t) / self.span)))


# ---------------------------------------------------------------- hand-held
def _noise(t: float, seed: int) -> float:
    """A smooth wander in about -1..1: value noise, the same every time."""
    def at(i):
        h = (i * 374761393 + seed * 668265263) & 0xFFFFFFFF
        h = ((h ^ (h >> 13)) * 1274126177) & 0xFFFFFFFF
        return ((h ^ (h >> 16)) & 0xFFFF) / 32767.5 - 1.0
    i = math.floor(t)
    k = smoother(t - i)
    return at(i) + (at(i + 1) - at(i)) * k


# name: (degrees of pitch, yaw, roll; centimetres; wanders a second)
SHAKES = {
    "Handheld": ((0.9, 1.0, 0.5), 1.4, 0.9),
    "Running": ((1.8, 1.2, 1.4), 5.0, 2.6),
    "Engine": ((0.16, 0.10, 0.22), 0.5, 11.0),
    "Impact": ((1.6, 1.4, 1.6), 3.0, 9.0),
}


def shake(kind: str, amount: float, t: float):
    """(pitch, yaw, roll in radians), (right, forward, up in metres) at t."""
    spec = SHAKES.get(kind)
    if spec is None or amount <= 0:
        return (0.0, 0.0, 0.0), (0.0, 0.0, 0.0)
    turn, move, rate = spec
    r = tuple(math.radians(turn[i]) * amount * (0.75 * _noise(t * rate, i + 1) + 0.25 * _noise(t * rate * 2.7, i + 11))
              for i in range(3))
    p = tuple(move / 100.0 * amount * _noise(t * rate * 0.8, i + 21) for i in range(3))
    return r, p
