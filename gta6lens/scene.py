# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""A scene: what the Synthesizer edits, saves and plays.

  * Camera clips, one after another on the main track with nothing between
    them. A clip is a camera move: keys (views at moments of its material)
    in the world or riding on a vehicle, a part of it cut out (`cut_in` to
    `cut_out`), a speed curve, a look-at target, a hand-held shake and the
    transition that leads into it.
  * Actors: props, people and vehicles, each on its own lane, standing or
    moving along keys or along a drive that was recorded, people with
    animations.
  * The world: time of day, weather, traffic and slow motion.

Everything is in GTA VI's frame (geom.py). Nothing here talks to the game:
`Scene.camera(t, places)` gives the camera at a moment, `Scene.cast(t)` where
everybody is; director.py plays them.
"""
from __future__ import annotations

import bisect
import copy
import json
import math
import os
import re
from dataclasses import asdict, dataclass, field
from pathlib import Path

from . import config, curves, geom

FOV_LIMITS = (5.0, 110.0)
STILL = 3.0                      # s: how long a clip with one view lasts
STEP = 2.0                       # s: from one new key to the next
SHORTEST = 0.2                   # s: the shortest piece of a clip
FLOW, STOP, LINE, HOLD = "flow", "stop", "line", "hold"
EASES = (FLOW, STOP, LINE, HOLD)
CUT, GLIDE, WHIP, ZOOM, FADE = "cut", "glide", "whip", "zoom", "fade"
TRANSITIONS = (CUT, GLIDE, WHIP, ZOOM, FADE)
TRANSITION_TIME = {GLIDE: 1.0, WHIP: 0.4, ZOOM: 0.6, FADE: 0.8}
PLAYER = -1                      # a look-at target: the player
PLAYER_CAR = 0                   # a vehicle: the player's


@dataclass
class Key:
    t: float
    pos: tuple
    quat: tuple
    fov: float
    ease: str = FLOW


@dataclass
class Clip:
    id: int
    name: str
    keys: list = field(default_factory=list)
    space: str = "world"         # or "car": metres along a vehicle's right / forward / up
    car: int = PLAYER_CAR        # which vehicle: an actor's id, or the player's
    cut_in: float = 0.0
    cut_out: float = STILL
    speed: tuple = curves.FLAT
    soft: bool = True            # starts and stops gently
    look: int | None = None      # looks at: an actor's id, PLAYER, or nothing
    look_up: float = 0.6         # metres above the target's middle
    shake: str = ""
    shake_amount: float = 0.5
    into: str = CUT              # the transition into this clip
    into_time: float = 0.0

    def warp(self) -> curves.Warp:
        k = (self.speed, self.cut_out - self.cut_in)
        if getattr(self, "_warp", (None,))[0] != k:
            self._warp = (k, curves.Warp(*k))
        return self._warp[1]

    @property
    def length(self) -> float:
        return self.warp().length

    def end_of_keys(self) -> float:
        return self.keys[-1].t if self.keys else 0.0


@dataclass
class Mark:
    """An actor's place at a moment of the timeline."""
    t: float
    pos: tuple
    heading: float
    ease: str = FLOW


@dataclass
class Act:
    """An animation a person plays from a moment on."""
    t: float
    name: str
    dict: int
    clip: int
    loop: bool = True
    upper: bool = False


@dataclass
class Actor:
    id: int
    kind: str                    # "prop", "ped", "vehicle"
    model: str                   # hash, 16 hex digits
    name: str
    marks: list = field(default_factory=list)
    path: list = field(default_factory=list)   # a recorded drive: [t, x, y, z, heading] from path_at
    path_at: float = 0.0
    acts: list = field(default_factory=list)
    start: float = 0.0
    end: float | None = None     # None: to the end of the scene
    config: tuple = (0, 0)
    hidden: bool = False


@dataclass
class World:
    clock: int | None = None     # minutes since midnight
    hold_clock: bool = True
    weather: int = 0
    traffic: float | None = None
    slow_game: bool = False      # the game slows down with the camera's speed curve


@dataclass
class Pose:
    space: str
    pos: tuple
    quat: tuple
    fov: float
    car: int = PLAYER_CAR


@dataclass
class Place:
    """Where an actor is now, for the camera mod."""
    actor: Actor
    pos: tuple
    heading: float
    vel: tuple
    moving: bool
    act: Act | None
    act_index: int


# ------------------------------------------------------------------ maths
def _slope(ts, vs, i, soft, eases):
    """The speed through value i of a row of vectors: smooth through keys in
    the middle, still at a stop."""
    n = len(ts)
    if eases[i] in (STOP, HOLD) or (i > 0 and eases[i - 1] == HOLD):
        return tuple(0.0 for _ in vs[i])
    if i == 0 or i == n - 1:
        if soft or n == 1:
            return tuple(0.0 for _ in vs[i])
        a, b = (0, 1) if i == 0 else (n - 2, n - 1)
        d = max(1e-6, ts[b] - ts[a])
        return tuple((y - x) / d for x, y in zip(vs[a], vs[b]))
    d0, d1 = max(1e-6, ts[i] - ts[i - 1]), max(1e-6, ts[i + 1] - ts[i])
    s0 = [(b - a) / d0 for a, b in zip(vs[i - 1], vs[i])]
    s1 = [(b - a) / d1 for a, b in zip(vs[i], vs[i + 1])]
    m = [(x * d1 + y * d0) / (d0 + d1) for x, y in zip(s0, s1)]
    # never so fast that it swings past a key
    size = geom.length(m) if len(m) > 1 else abs(m[0])
    most = 3.0 * min(math.sqrt(sum(x * x for x in s0)), math.sqrt(sum(x * x for x in s1)))
    if size > most > 0:
        m = [x * most / size for x in m]
    elif most == 0:
        m = [0.0] * len(m)
    return tuple(m)


def _hermite(a, b, ma, mb, k, span):
    k2, k3 = k * k, k * k * k
    h0, h1, h2, h3 = 2 * k3 - 3 * k2 + 1, k3 - 2 * k2 + k, -2 * k3 + 3 * k2, k3 - k2
    return tuple(h0 * x + h1 * span * mx + h2 * y + h3 * span * my for x, y, mx, my in zip(a, b, ma, mb))


def _turn(qa, qb):
    """The turn from qa to qb as a vector in qa's own frame (the short way)."""
    d = geom.q_mul(geom.q_conj(qa), qb)
    if d[3] < 0:
        d = tuple(-v for v in d)
    s = math.sqrt(d[0] ** 2 + d[1] ** 2 + d[2] ** 2)
    if s < 1e-9:
        return (0.0, 0.0, 0.0)
    a = 2.0 * math.atan2(s, d[3])
    return tuple(v / s * a for v in d[:3])


def _turned(q, v):
    a = math.sqrt(sum(x * x for x in v))
    if a < 1e-9:
        return q
    s = math.sin(a / 2) / a
    return geom.q_norm(geom.q_mul(q, (v[0] * s, v[1] * s, v[2] * s, math.cos(a / 2))))


def sample_keys(keys, s: float, soft: bool = True):
    """The view between keys at s: (pos, quat, fov)."""
    if len(keys) == 1 or s <= keys[0].t:
        k = keys[0]
        return tuple(k.pos), tuple(k.quat), k.fov
    if s >= keys[-1].t:
        k = keys[-1]
        return tuple(k.pos), tuple(k.quat), k.fov
    ts = [k.t for k in keys]
    i = min(len(keys) - 2, bisect.bisect_right(ts, s) - 1)
    a, b = keys[i], keys[i + 1]
    if a.ease == HOLD:
        return tuple(a.pos), tuple(a.quat), a.fov
    span = max(1e-6, b.t - a.t)
    k = (s - a.t) / span
    la, lb = (math.log(a.fov),), (math.log(b.fov),)
    turn = _turn(a.quat, b.quat)
    if a.ease == LINE:
        fov = math.exp(la[0] + (lb[0] - la[0]) * k)
        return tuple(x + (y - x) * k for x, y in zip(a.pos, b.pos)), _turned(a.quat, tuple(v * k for v in turn)), fov
    es = [q.ease for q in keys]
    ps = [q.pos for q in keys]
    fs = [(math.log(q.fov),) for q in keys]
    pos = _hermite(a.pos, b.pos, _slope(ts, ps, i, soft, es), _slope(ts, ps, i + 1, soft, es), k, span)
    fov = math.exp(_hermite(la, lb, _slope(ts, fs, i, soft, es), _slope(ts, fs, i + 1, soft, es), k, span)[0])

    def spin(j):
        """The turning speed through key j, in its own frame."""
        n = len(keys)
        if es[j] in (STOP, HOLD) or (j > 0 and es[j - 1] == HOLD):
            return (0.0, 0.0, 0.0)
        before = tuple(v / max(1e-6, ts[j] - ts[j - 1]) for v in _turn(keys[j - 1].quat, keys[j].quat)) if j else None
        after = tuple(v / max(1e-6, ts[j + 1] - ts[j]) for v in _turn(keys[j].quat, keys[j + 1].quat)) if j < n - 1 else None
        if before is None or after is None:
            return (0.0, 0.0, 0.0) if soft else (after or before)
        d0, d1 = ts[j] - ts[j - 1], ts[j + 1] - ts[j]
        return tuple((x * d1 + y * d0) / max(1e-6, d0 + d1) for x, y in zip(before, after))
    quat = _turned(a.quat, _hermite((0.0, 0.0, 0.0), turn, spin(i), spin(i + 1), k, span))
    return pos, quat, max(FOV_LIMITS[0], min(FOV_LIMITS[1], fov))


def look_at(pos, target):
    """Level, facing target: a quaternion."""
    d = tuple(b - a for a, b in zip(pos, target))
    n = geom.length(d)
    if n < 1e-3:
        return (0.0, 0.0, 0.0, 1.0)
    yaw = math.atan2(-d[0], d[1])
    return geom.q_from_angles(math.asin(max(-1.0, min(1.0, d[2] / n))), 0.0, yaw)


def to_car(frame, pos, quat):
    """A world view in a vehicle's frame: metres along its right / forward /
    up from its origin, the look relative to it."""
    origin, axes = frame
    d = tuple(p - o for p, o in zip(pos, origin))
    lc = [tuple(geom.dot(c, a) for a in axes) for c in geom.q_cols(quat)]
    return tuple(geom.dot(d, a) for a in axes), geom.q_from_cols(*lc)


def to_world(frame, pos, quat):
    origin, axes = frame
    wp = tuple(origin[i] + sum(axes[j][i] * pos[j] for j in range(3)) for i in range(3))
    wc = [tuple(sum(axes[j][i] * c[j] for j in range(3)) for i in range(3)) for c in geom.q_cols(quat)]
    return wp, geom.q_from_cols(*wc)


def frame_of(pos, heading):
    s, c = math.sin(heading), math.cos(heading)
    return tuple(pos), ((c, s, 0.0), (-s, c, 0.0), (0.0, 0.0, 1.0))


# ------------------------------------------------------------------ the scene
class Scene:
    def __init__(self, name="Untitled"):
        self.name = name
        self.aspect = "16:9"
        self.clips: list[Clip] = []
        self.actors: list[Actor] = []
        self.world = World()
        self._next = 1
        self._times = None

    def new_id(self) -> int:
        self._next += 1
        return self._next - 1

    def touch(self):
        """Something changed: worked-out times are out of date."""
        self._times = None

    # ---- the main track
    def starts(self) -> list[float]:
        out, t = [], 0.0
        for c in self.clips:
            out.append(t)
            t += c.length
        return out

    @property
    def duration(self) -> float:
        cam = sum(c.length for c in self.clips)
        if cam > 0:
            return cam
        ends = [a.end if a.end is not None else 0.0 for a in self.actors]
        ends += [m.t for a in self.actors for m in a.marks]
        ends += [a.path_at + a.path[-1][0] for a in self.actors if a.path]
        return max(ends, default=0.0)

    def at(self, t: float):
        """(index, seconds into it) of the clip at t, or None without clips."""
        if not self.clips:
            return None
        starts = self.starts()
        i = max(0, min(len(self.clips) - 1, bisect.bisect_right(starts, t + 1e-9) - 1))
        return i, t - starts[i]

    def clip(self, cid):
        return next((c for c in self.clips if c.id == cid), None)

    def actor(self, aid):
        return next((a for a in self.actors if a.id == aid), None)

    def start_of(self, cid) -> float:
        for c, s in zip(self.clips, self.starts()):
            if c.id == cid:
                return s
        return 0.0

    def add_view(self, pos, quat, fov, space="world", car=PLAYER_CAR, clip=None, at=None) -> tuple:
        """Keeps a view. In `clip` at the moment `at` of its material (over a
        key that is already there), after its last key without `at`; a new
        clip without `clip`. Returns (clip, key)."""
        fov = max(FOV_LIMITS[0], min(FOV_LIMITS[1], float(fov)))
        if clip is None:
            clip = Clip(self.new_id(), f"Shot {len(self.clips) + 1}", space=space, car=car)
            self.clips.append(clip)
        if not clip.keys:
            at = 0.0
        elif at is None:
            at = clip.end_of_keys() + STEP
        near = min(clip.keys, key=lambda k: abs(k.t - at), default=None)
        if near is not None and abs(near.t - at) < 0.08:
            near.pos, near.quat, near.fov = tuple(pos), tuple(quat), fov
            key = near
        else:
            key = Key(at, tuple(pos), tuple(quat), fov)
            clip.keys.append(key)
            clip.keys.sort(key=lambda k: k.t)
        if len(clip.keys) > 1 and key is clip.keys[-1]:
            # a still becomes a move as long as its keys; a longer move grows
            clip.cut_out = max(key.t, clip.cut_in + SHORTEST) if len(clip.keys) == 2 else max(clip.cut_out, key.t)
        self.touch()
        return clip, key

    def remove_key(self, clip, key):
        clip.keys.remove(key)
        if not clip.keys:
            self.remove_clip(clip)
        elif len(clip.keys) == 1:
            clip.cut_in, clip.cut_out = 0.0, max(SHORTEST, clip.cut_out - clip.cut_in)
            clip.keys[0].t = 0.0
        self.touch()

    def move_key(self, clip, key, t):
        i = clip.keys.index(key)
        lo = clip.keys[i - 1].t + 0.1 if i else 0.0
        hi = clip.keys[i + 1].t - 0.1 if i + 1 < len(clip.keys) else math.inf
        old_end = clip.end_of_keys()
        key.t = max(lo, min(hi, t))
        if i == len(clip.keys) - 1 and i and abs(clip.cut_out - old_end) < 1e-3:
            clip.cut_out = max(clip.cut_in + SHORTEST, key.t)
        self.touch()

    def remove_clip(self, clip):
        self.clips.remove(clip)
        if self.clips:
            self.clips[0].into, self.clips[0].into_time = CUT, 0.0
        self.touch()

    def move_clip(self, clip, to: int):
        self.clips.remove(clip)
        self.clips.insert(max(0, min(len(self.clips), to)), clip)
        self.clips[0].into, self.clips[0].into_time = CUT, 0.0
        self.touch()

    def split(self, t: float):
        """Cuts the clip at t in two; the second one, or None (too near an edge)."""
        got = self.at(t)
        if got is None:
            return None
        i, inside = got
        c = self.clips[i]
        s = c.warp().material(inside)
        span = c.cut_out - c.cut_in
        if s < SHORTEST or span - s < SHORTEST:
            return None
        second = copy.deepcopy(c)
        second.id = self.new_id()
        second.into, second.into_time = CUT, 0.0
        first_speed, second.speed = curves.part(c.warp().points, 0.0, s / span), curves.part(c.warp().points, s / span, 1.0)
        second.cut_in = c.cut_in + s
        c.cut_out, c.speed = c.cut_in + s, first_speed
        self.clips.insert(i + 1, second)
        self.touch()
        return second

    def trim(self, clip, left=None, right=None):
        """Moves an edge of a clip's cut-out piece (seconds of its material)."""
        if left is not None:
            clip.cut_in = max(0.0, min(clip.cut_out - SHORTEST, left))
        if right is not None:
            clip.cut_out = max(clip.cut_in + SHORTEST, min(600.0, right))
        self.touch()

    def set_length(self, clip, seconds: float):
        """The clip lasts this long: a still is held for it, a move runs its keys closer or further apart."""
        seconds = max(SHORTEST, min(600.0, seconds))
        k = seconds / clip.length
        if len(clip.keys) > 1:
            for key in clip.keys:
                key.t *= k
            clip.cut_in *= k
        clip.cut_out = clip.cut_in + (clip.cut_out - clip.cut_in) * k if len(clip.keys) < 2 else clip.cut_out * k
        self.touch()

    def even_out(self, clip):
        """The same speed from key to key: their times follow the way between them."""
        if len(clip.keys) < 3:
            return
        way = [0.0]
        for a, b in zip(clip.keys, clip.keys[1:]):
            d = math.dist(a.pos, b.pos)
            turn = math.sqrt(sum(v * v for v in _turn(a.quat, b.quat)))
            way.append(way[-1] + max(0.05, d + turn * 2.0))     # a radian counts as two metres
        t0, t1 = clip.keys[0].t, clip.keys[-1].t
        for k, w in zip(clip.keys, way):
            k.t = t0 + (t1 - t0) * w / way[-1]
        self.touch()

    def set_transition(self, clip, kind, seconds=None):
        if clip is self.clips[0] or kind == CUT:
            clip.into, clip.into_time = CUT, 0.0
        else:
            clip.into = kind
            clip.into_time = TRANSITION_TIME[kind] if seconds is None else max(0.1, min(5.0, seconds))
        self.touch()

    def transition_time(self, i: int) -> float:
        """How long the transition into clip i really is: never past the middle of a clip."""
        if i <= 0 or self.clips[i].into == CUT:
            return 0.0
        return min(self.clips[i].into_time, self.clips[i - 1].length, self.clips[i].length)

    # ---- the camera
    def _view(self, clip, inside: float, t: float, places) -> Pose | None:
        s = clip.cut_in + clip.warp().material(inside)
        pos, quat, fov = sample_keys(clip.keys, s, clip.soft)
        frame = None
        if clip.look is not None:
            target = places.point(clip.look, t)
            if target is not None:
                target = (target[0], target[1], target[2] + clip.look_up)
                if clip.space == "car":
                    frame = places.car(clip.car, t)
                    if frame is not None:
                        target, _ = to_car(frame, target, (0.0, 0.0, 0.0, 1.0))
                        quat = look_at(pos, target)
                else:
                    quat = look_at(pos, target)
        if clip.shake:
            turn, move = curves.shake(clip.shake, clip.shake_amount, t)
            cols = geom.q_cols(quat)
            pos = tuple(pos[i] + sum(cols[j][i] * move[j] for j in range(3)) for i in range(3))
            quat = geom.q_norm(geom.q_mul(quat, geom.q_from_angles(turn[0], turn[2], turn[1])))
        return Pose(clip.space, pos, quat, fov, clip.car)

    def camera(self, t: float, places) -> Pose | None:
        """The camera at t. `places` knows where things are in the game:
        car(id, t) -> (origin, (right, forward, up)) and point(id, t)."""
        got = self.at(max(0.0, min(self.duration, t)))
        if got is None:
            return None
        i, inside = got
        # inside a transition? It is centred on the cut.
        for j in (i, i + 1):
            if not 0 < j < len(self.clips):
                continue
            span = self.transition_time(j)
            if span <= 0 or self.clips[j].into == FADE:
                continue
            cut = self.start_of(self.clips[j].id)
            k = (t - (cut - span / 2)) / span
            if 0.0 < k < 1.0:
                a, b = self.clips[j - 1], self.clips[j]
                pa = self._view(a, t - cut + a.length, t, places)
                pb = self._view(b, t - cut, t, places)
                return self._between(pa, pb, k, b.into, t, places)
        return self._view(self.clips[i], inside, t, places)

    @staticmethod
    def _between(a, b, k, kind, t, places):
        same = a.space == b.space and (a.space == "world" or a.car == b.car)
        if not same:
            for p in (a, b):
                if p.space == "car":
                    frame = places.car(p.car, t)
                    if frame is None:
                        return b if k >= 0.5 else a
                    p.pos, p.quat = to_world(frame, p.pos, p.quat)
                    p.space = "world"
        e = curves.smoother(k)
        if kind == WHIP:
            e = curves.smoother(curves.smoother(k))
        pos = tuple(x + (y - x) * e for x, y in zip(a.pos, b.pos))
        quat = geom.q_slerp(a.quat, b.quat, e)
        fov = math.exp(math.log(a.fov) + (math.log(b.fov) - math.log(a.fov)) * e)
        if kind == ZOOM:                       # through the cut on a long lens
            fov *= 1.0 - 0.55 * math.sin(math.pi * k) ** 2
        return Pose(a.space, pos, quat, max(FOV_LIMITS[0], min(FOV_LIMITS[1], fov)), a.car)

    def fades(self):
        """[(middle, seconds)] of the fades through black."""
        out = []
        for i, s in enumerate(self.starts()):
            if i and self.clips[i].into == FADE:
                out.append((s, self.transition_time(i)))
        return out

    def darkness(self, t: float) -> float:
        """How black the picture is at t (0..1), for the preview."""
        return max((max(0.0, 1.0 - abs(t - m) / (d / 2)) for m, d in self.fades() if d > 0), default=0.0)

    # ---- time
    def game_speed(self, t: float) -> float:
        """How fast the game runs at t: slow parts of the camera's speed curve slow it too."""
        if not self.world.slow_game or not self.clips:
            return 1.0
        i, inside = self.at(max(0.0, min(self.duration, t)))
        return max(0.05, min(1.0, self.clips[i].warp().speed(inside)))

    def game_time(self, t: float) -> float:
        """How long the game has run when the timeline is at t."""
        if not self.world.slow_game or not self.clips:
            return t
        rate = 60
        if self._times is None:
            n = int(self.duration * rate) + 2
            row = [0.0]
            for i in range(n):
                row.append(row[-1] + self.game_speed((i + 0.5) / rate) / rate)
            self._times = row
        x = max(0.0, t * rate)
        i = min(len(self._times) - 2, int(x))
        return self._times[i] + (self._times[i + 1] - self._times[i]) * min(1.0, x - i)

    # ---- the actors
    @staticmethod
    def place_of(a: Actor, t: float):
        """(pos, heading) of an actor at a moment of game time."""
        if a.path:
            s = t - a.path_at
            row = a.path
            if s <= row[0][0]:
                return tuple(row[0][1:4]), row[0][4]
            if s >= row[-1][0]:
                return tuple(row[-1][1:4]), row[-1][4]
            i = bisect.bisect_right(row, s, key=lambda p: p[0]) - 1
            p, q = row[i], row[i + 1]
            k = (s - p[0]) / max(1e-6, q[0] - p[0])
            return (tuple(p[j] + (q[j] - p[j]) * k for j in (1, 2, 3)), p[4] + geom.wrap(q[4] - p[4]) * k)
        if not a.marks:
            return (0.0, 0.0, 0.0), 0.0
        m = a.marks
        if len(m) == 1 or t <= m[0].t:
            return tuple(m[0].pos), m[0].heading
        if t >= m[-1].t:
            return tuple(m[-1].pos), m[-1].heading
        ts = [x.t for x in m]
        i = bisect.bisect_right(ts, t) - 1
        p, q = m[i], m[i + 1]
        if p.ease == HOLD:
            return tuple(p.pos), p.heading
        span = max(1e-6, q.t - p.t)
        k = (t - p.t) / span
        turn = geom.wrap(q.heading - p.heading)
        if p.ease == LINE:
            return tuple(x + (y - x) * k for x, y in zip(p.pos, q.pos)), p.heading + turn * k
        ps, es = [x.pos for x in m], [x.ease for x in m]
        pos = _hermite(p.pos, q.pos, _slope(ts, ps, i, True, es), _slope(ts, ps, i + 1, True, es), k, span)
        return pos, p.heading + turn * curves.smooth(k)

    def cast(self, t: float) -> list[Place]:
        """Where everybody is at t (the timeline's time)."""
        out = []
        g = self.game_time(t)
        for a in self.actors:
            if a.hidden or t < a.start - 1e-6 or (a.end is not None and t > a.end + 1e-6):
                continue
            pos, heading = self.place_of(a, g)
            h = 0.05
            before, _ = self.place_of(a, g - h)
            after, _ = self.place_of(a, g + h)
            vel = tuple((y - x) / (2 * h) for x, y in zip(before, after))
            moving = geom.length(vel) > 0.05
            act, n = None, 0
            for i, x in enumerate(sorted(a.acts, key=lambda x: x.t)):
                if x.t <= g + 1e-6:
                    act, n = x, i + 1
            out.append(Place(a, pos, geom.wrap(heading), vel, moving, act, n))
        return out

    def add_actor(self, kind, model, name, pos, heading, config=(0, 0)) -> Actor:
        a = Actor(self.new_id(), kind, model, name, marks=[Mark(0.0, tuple(pos), heading)], config=tuple(config))
        self.actors.append(a)
        self.touch()
        return a

    def mark_actor(self, a: Actor, t: float, pos, heading):
        """The actor is there at t: moves the mark at that moment, or adds one."""
        g = self.game_time(t)
        near = min(a.marks, key=lambda m: abs(m.t - g), default=None)
        if near is not None and abs(near.t - g) < 0.08:
            near.pos, near.heading = tuple(pos), heading
            return near
        m = Mark(g, tuple(pos), heading)
        a.marks.append(m)
        a.marks.sort(key=lambda x: x.t)
        self.touch()
        return m

    def remove_actor(self, a: Actor):
        self.actors.remove(a)
        for c in self.clips:
            if c.look == a.id:
                c.look = None
            if c.space == "car" and c.car == a.id:
                c.car = PLAYER_CAR
        self.touch()

    # ---- saving
    def to_dict(self) -> dict:
        return {"format": "gta6lens-scene", "version": 1, "name": self.name, "aspect": self.aspect,
                "next": self._next, "world": asdict(self.world),
                "clips": [asdict(c) for c in self.clips], "actors": [asdict(a) for a in self.actors]}

    @classmethod
    def from_dict(cls, doc: dict) -> "Scene":
        if doc.get("format") != "gta6lens-scene":
            raise ValueError("this isn't a GTA6Lens scene")
        if int(doc.get("version", 0)) > 1:
            raise ValueError("this scene was made by a newer GTA6Lens")
        s = cls(str(doc.get("name", "Untitled")))
        s.aspect = str(doc.get("aspect", "16:9"))
        s.world = World(**_known(World, doc.get("world", {})))
        for c in doc.get("clips", ()):
            keys = [Key(**_known(Key, k)) for k in c.get("keys", ())]
            for k in keys:
                k.pos, k.quat = _nums(k.pos, 3), geom.q_norm(_nums(k.quat, 4))
                k.fov = max(FOV_LIMITS[0], min(FOV_LIMITS[1], float(k.fov)))
                k.ease = k.ease if k.ease in EASES else FLOW
            if not keys:
                continue
            clip = Clip(**{**_known(Clip, c), "keys": sorted(keys, key=lambda k: k.t)})
            clip.speed = curves.clean(clip.speed)
            clip.into = clip.into if clip.into in TRANSITIONS else CUT
            clip.cut_out = max(clip.cut_in + SHORTEST, float(clip.cut_out))
            s.clips.append(clip)
        for a in doc.get("actors", ()):
            actor = Actor(**{**_known(Actor, a), "marks": [Mark(**_known(Mark, m)) for m in a.get("marks", ())],
                             "acts": [Act(**_known(Act, m)) for m in a.get("acts", ())]})
            for m in actor.marks:
                m.pos = _nums(m.pos, 3)
            actor.config = tuple(int(v) for v in actor.config)
            int(actor.model, 16)
            s.actors.append(actor)
        ids = [c.id for c in s.clips] + [a.id for a in s.actors]
        if len(set(ids)) != len(ids):
            raise ValueError("two parts of the scene have the same number")
        s._next = max([int(doc.get("next", 1))] + [i + 1 for i in ids])
        return s


def _known(cls, doc):
    names = cls.__dataclass_fields__
    return {k: v for k, v in doc.items() if k in names}


def _nums(v, n):
    out = tuple(float(x) for x in v)
    if len(out) != n or not all(math.isfinite(x) for x in out):
        raise ValueError("a position in the scene isn't readable")
    return out


# ------------------------------------------------------------------ files
def folder() -> Path:
    d = config.data_dir() / "scenes"
    d.mkdir(parents=True, exist_ok=True)
    return d


def safe_name(name: str) -> str:
    name = re.sub(r'[<>:"/\\|?*\x00-\x1f]', "", name).strip(" .")[:60]
    if not name or re.fullmatch(r"(?i)(con|prn|aux|nul|com\d|lpt\d)", name):
        return "Untitled"
    return name


def save(scene: Scene, path: Path | None = None) -> Path:
    path = path or folder() / f"{safe_name(scene.name)}.json"
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(json.dumps(scene.to_dict(), indent=1), encoding="utf-8")
    os.replace(tmp, path)
    return path


def load(path: Path) -> Scene:
    return Scene.from_dict(json.loads(Path(path).read_text(encoding="utf-8")))


def saved() -> list[Path]:
    return sorted(folder().glob("*.json"), key=lambda p: p.stat().st_mtime, reverse=True)
