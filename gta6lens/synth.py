# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""The Synthesizer: camera moves made of keys, laid out on a timeline.

A *sequence* is a row of *shots* played one after another (and looped if
asked). A shot is a run of *keys*: a time from the shot's start, a position,
a rotation and a field of view. Press Key and the camera on screen becomes a
key at the playhead; three keys and Play is a camera move.

Each shot lives in one space:

  * "world": the keys are places in the world (GTA VI's x east, y north,
    z up). The camera flies through them whatever the player does.
  * "car": the keys are metres along the player's vehicle's right, forward
    and up axes from its origin, the look relative to the vehicle. The camera
    rides along with the car, like a rig bolted to it.

Between keys (all in GTA VI's frame, so a key goes straight to the camera
mod's ring with nothing to convert):

  * position and field of view: a cubic Hermite through the keys whose
    tangents come from the neighbouring keys and their times, so speed
    carries smoothly through a key even when keys are unevenly spaced;
  * rotation: Shoemake's squad through the keys (a smooth turn, no kink at
    a key);
  * a key's `ease` shapes the move that leaves it: "smooth" (the curve
    above), "linear" (a straight line at constant speed) or "hold" (stay
    until the next key, then cut);
  * a shot's `ease_in` / `ease_out` start and end it at rest (tangent zero)
    or already moving (tangent along the first / last stretch).

Before its first key a shot holds the first pose, after its last the last.
Everything is a function of the playhead, so scrubbing shows exactly what
playback will.
"""
from __future__ import annotations

import copy
import json
import math
import os
import re
from dataclasses import dataclass, field
from pathlib import Path

from . import config, geom

SPACES = ("world", "car")
EASES = ("smooth", "linear", "hold")
MIN_SHOT = 1.0                     # seconds: the shortest shot
DEFAULT_STEP = 3.0                 # Key moves the playhead on this far
FOV_LIMITS = (5.0, 110.0)
UNDO_DEPTH = 100


def _num(v, default, lo=-1e7, hi=1e7):
    try:
        f = float(v)
    except (TypeError, ValueError):
        return default
    return max(lo, min(hi, f)) if math.isfinite(f) else default


def _vec(v, n, default):
    if isinstance(v, (list, tuple)) and len(v) == n:
        out = tuple(_num(x, None) for x in v)
        if None not in out:
            return out
    return default


@dataclass
class Pose:
    """Where the camera is: space ("world" / "car"), position, quaternion
    (columns right, forward, up), vertical field of view (degrees)."""
    space: str
    pos: tuple
    quat: tuple
    fov: float


@dataclass
class Key:
    t: float
    pos: tuple
    quat: tuple
    fov: float = 50.0
    ease: str = "smooth"

    def to_dict(self):
        return {"t": round(self.t, 4), "pos": [round(v, 4) for v in self.pos],
                "quat": [round(v, 6) for v in self.quat], "fov": round(self.fov, 3), "ease": self.ease}

    @classmethod
    def from_dict(cls, d):
        if not isinstance(d, dict):
            raise ValueError("a key must be an object")
        pos = _vec(d.get("pos"), 3, None)
        quat = _vec(d.get("quat"), 4, None)
        if pos is None or quat is None:
            raise ValueError("a key needs pos [x, y, z] and quat [x, y, z, w]")
        ease = d.get("ease") if d.get("ease") in EASES else "smooth"
        return cls(t=_num(d.get("t"), 0.0, 0.0, 3600.0), pos=pos, quat=geom.q_norm(quat),
                   fov=_num(d.get("fov"), 50.0, *FOV_LIMITS), ease=ease)

    def angles_deg(self):
        """(yaw, pitch, roll) in degrees, for people."""
        p, r, y = geom.q_angles(self.quat)
        return math.degrees(y), math.degrees(p), math.degrees(r)

    def set_angles_deg(self, yaw, pitch, roll):
        self.quat = geom.q_from_angles(math.radians(pitch), math.radians(roll), math.radians(yaw))


@dataclass
class Shot:
    name: str = "Shot"
    space: str = "world"
    keys: list = field(default_factory=list)
    tail: float = 0.0              # seconds held after the last key
    ease_in: bool = True
    ease_out: bool = True

    @property
    def last(self) -> float:
        return self.keys[-1].t if self.keys else 0.0

    @property
    def length(self) -> float:
        """The shot runs to its last key, plus the tail."""
        return max(MIN_SHOT, self.last + self.tail)

    def set_length(self, length: float):
        self.tail = max(0.0, min(3600.0, length) - self.last)

    def sort(self):
        self.keys.sort(key=lambda k: k.t)

    def fit(self):
        """Keys in time order."""
        self.sort()

    # ---- sampling ----
    def _tangents(self, values):
        """Per-second tangents at each key, from its neighbours' values and times."""
        ks = self.keys
        n = len(ks)
        out = []
        for i in range(n):
            if n == 1:
                out.append(tuple(0.0 for _ in values[0]))
                continue
            if i == 0:
                if self.ease_in:
                    out.append(tuple(0.0 for _ in values[0]))
                    continue
                a, b = 0, 1
            elif i == n - 1:
                if self.ease_out:
                    out.append(tuple(0.0 for _ in values[0]))
                    continue
                a, b = n - 2, n - 1
            else:
                a, b = i - 1, i + 1
            span = max(1e-3, ks[b].t - ks[a].t)
            out.append(tuple((y - x) / span for x, y in zip(values[a], values[b])))
        return out

    def sample(self, t: float) -> Pose | None:
        """The pose at `t` seconds into the shot (None with no keys)."""
        ks = self.keys
        if not ks:
            return None
        if t <= ks[0].t or len(ks) == 1:
            k = ks[0]
            return Pose(self.space, k.pos, k.quat, k.fov)
        if t >= ks[-1].t:
            k = ks[-1]
            return Pose(self.space, k.pos, k.quat, k.fov)
        i = 0
        while i < len(ks) - 2 and ks[i + 1].t <= t:
            i += 1
        a, b = ks[i], ks[i + 1]
        span = b.t - a.t
        if span < 1e-6:
            return Pose(self.space, b.pos, b.quat, b.fov)
        s = (t - a.t) / span
        if a.ease == "hold":
            return Pose(self.space, a.pos, a.quat, a.fov)
        quats = geom.q_align([k.quat for k in ks])
        if a.ease == "linear":
            pos = tuple(x + (y - x) * s for x, y in zip(a.pos, b.pos))
            fov = a.fov + (b.fov - a.fov) * s
            quat = geom.q_slerp(quats[i], quats[i + 1], s)
            return Pose(self.space, pos, quat, fov)
        vals = [k.pos + (k.fov,) for k in ks]
        tans = self._tangents(vals)
        # A straight (linear) stretch next to a curve: the curve meets it
        # along the line, so there's no kink at the shared key.
        m1, m2 = tans[i], tans[i + 1]
        if b.ease == "linear" and i + 2 < len(ks):
            m2 = tuple((y - x) / max(1e-3, ks[i + 2].t - b.t) for x, y in zip(vals[i + 1], vals[i + 2]))
        if i > 0 and ks[i - 1].ease in ("linear", "hold"):
            m1 = (tuple((y - x) / max(1e-3, a.t - ks[i - 1].t) for x, y in zip(vals[i - 1], vals[i]))
                  if ks[i - 1].ease == "linear" else tuple(0.0 for _ in vals[i]))
        v = geom.hermite(vals[i], vals[i + 1], m1, m2, s, span)
        q_prev = quats[i - 1] if i > 0 and ks[i - 1].ease == "smooth" else quats[i]
        q_next = quats[i + 2] if i + 2 < len(ks) and b.ease == "smooth" else quats[i + 1]
        s1 = geom.squad_inner(q_prev, quats[i], quats[i + 1])
        s2 = geom.squad_inner(quats[i], quats[i + 1], q_next)
        if i == 0 and self.ease_in:
            s1 = quats[i]
        if i + 2 >= len(ks) and self.ease_out:
            s2 = quats[i + 1]
        # ease the turn's start and end like the position's
        k = s
        if (i == 0 and self.ease_in) and (i + 2 >= len(ks) and self.ease_out):
            k = geom.smoothstep(s)
        elif i == 0 and self.ease_in:
            k = s * s * (2 - s)          # starts at rest, leaves at speed
        elif i + 2 >= len(ks) and self.ease_out:
            k = s * (1 + s - s * s)      # arrives at rest
        quat = geom.squad(quats[i], quats[i + 1], s1, s2, k)
        fov = max(FOV_LIMITS[0], min(FOV_LIMITS[1], v[3]))
        return Pose(self.space, v[:3], quat, fov)

    def to_dict(self):
        return {"name": self.name, "space": self.space, "tail": round(self.tail, 4),
                "ease_in": self.ease_in, "ease_out": self.ease_out,
                "keys": [k.to_dict() for k in self.keys]}

    @classmethod
    def from_dict(cls, d):
        if not isinstance(d, dict):
            raise ValueError("a shot must be an object")
        keys = [Key.from_dict(k) for k in d.get("keys") or []][:500]
        s = cls(name=str(d.get("name") or "Shot")[:60],
                space=d.get("space") if d.get("space") in SPACES else "world",
                keys=keys, tail=_num(d.get("tail"), 0.0, 0.0, 3600.0),
                ease_in=bool(d.get("ease_in", True)), ease_out=bool(d.get("ease_out", True)))
        s.fit()
        return s


@dataclass
class Sequence:
    name: str = "Untitled"
    shots: list = field(default_factory=list)
    loop: bool = False
    take: str | None = None        # a Take that plays along (takes.py), by name

    @property
    def duration(self) -> float:
        return sum(s.length for s in self.shots)

    def shot_start(self, index: int) -> float:
        return sum(s.length for s in self.shots[:index])

    def locate(self, t: float):
        """(shot index, seconds into it) at sequence time t; None with no shots."""
        if not self.shots:
            return None
        start = 0.0
        for i, s in enumerate(self.shots):
            if t < start + s.length or i == len(self.shots) - 1:
                return i, max(0.0, min(s.length, t - start))
            start += s.length
        return None

    def sample(self, t: float) -> Pose | None:
        got = self.locate(t)
        if got is None:
            return None
        i, local = got
        return self.shots[i].sample(local)

    def to_dict(self):
        return {"format": "gta6lens-sequence", "version": 1, "name": self.name, "loop": self.loop,
                "take": self.take, "shots": [s.to_dict() for s in self.shots]}

    @classmethod
    def from_dict(cls, d):
        if not isinstance(d, dict) or d.get("format") != "gta6lens-sequence":
            raise ValueError("not a GTA6Lens sequence")
        take = d.get("take")
        return cls(name=str(d.get("name") or "Untitled")[:60],
                   shots=[Shot.from_dict(s) for s in d.get("shots") or []][:200],
                   loop=bool(d.get("loop", False)),
                   take=str(take)[:80] if isinstance(take, str) and take else None)


# ---------------------------------------------------------------- files
def sequences_dir() -> Path:
    p = config.data_dir() / "sequences"
    p.mkdir(parents=True, exist_ok=True)
    return p


def safe_name(name: str) -> str:
    """A file name from a person's name for something (no path tricks)."""
    s = re.sub(r"[^\w \-().]+", "_", str(name)).strip(" .")[:60]
    return s or "Untitled"


def save(seq: Sequence, folder: Path | None = None) -> Path:
    folder = folder or sequences_dir()
    path = folder / (safe_name(seq.name) + ".json")
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(seq.to_dict(), indent=1), encoding="utf-8")
    os.replace(tmp, path)
    return path


def load(path) -> Sequence:
    return Sequence.from_dict(json.loads(Path(path).read_text(encoding="utf-8")))


def list_saved(folder: Path | None = None) -> list[str]:
    folder = folder or sequences_dir()
    return sorted((p.stem for p in folder.glob("*.json") if p.stem != "_autosave"), key=str.lower)


# ---------------------------------------------------------------- the deck
class Deck:
    """A sequence being edited and played: the playhead, play / pause / stop,
    loop, preview (the camera shows the playhead while not playing), and
    edits with undo. Not thread-safe by itself: the Studio holds its lock."""

    def __init__(self, seq: Sequence | None = None):
        self.seq = seq or Sequence()
        self.playhead = 0.0
        self.playing = False
        self.preview = False
        self.step = DEFAULT_STEP
        self.selected: tuple[int, int] | None = None      # (shot, key)
        self._t0 = 0.0
        self._from = 0.0
        self._undo: list = []
        self._redo: list = []
        self.dirty = False
        self.scene_length = 0.0        # a take playing along can run past the shots

    # ---- transport ----
    @property
    def duration(self) -> float:
        return max(self.seq.duration, self.scene_length)

    @property
    def engaged(self) -> bool:
        """The deck runs (playing, or showing the playhead)."""
        return (self.playing or self.preview) and self.duration > 0

    def time(self, now: float) -> float:
        if not self.playing:
            return self.playhead
        t = self._from + (now - self._t0)
        dur = self.duration
        if dur <= 0:
            return 0.0
        if t >= dur:
            if self.seq.loop:
                t = math.fmod(t, dur)
            else:
                t = dur
        return t

    def tick(self, now: float):
        """Moves the playhead; stops at the end unless looping. True when
        playback just reached the end."""
        if not self.playing:
            return False
        t = self.time(now)
        self.playhead = t
        if not self.seq.loop and t >= self.duration:
            self.playing = False
            self.preview = True          # hold the last frame until Stop
            return True
        return False

    def play(self, now: float):
        if self.duration <= 0:
            return
        if self.playhead >= self.duration - 1e-3:
            self.playhead = 0.0
        self._from = self.playhead
        self._t0 = now
        self.playing = True

    def pause(self, now: float):
        if self.playing:
            self.playhead = self.time(now)
            self.playing = False
            self.preview = True

    def toggle(self, now: float):
        if self.playing:
            self.pause(now)
        else:
            self.play(now)

    def stop(self):
        """Back to the start, and the camera back to the phone or the game."""
        self.playing = False
        self.preview = False
        self.playhead = 0.0

    def seek(self, t: float, now: float, preview: bool = True):
        self.playhead = max(0.0, min(self.duration, t))
        if self.playing:
            self._from, self._t0 = self.playhead, now
        elif preview and self.duration > 0:
            self.preview = True

    def pose(self, now: float) -> Pose | None:
        if not self.engaged:
            return None
        return self.seq.sample(self.time(now))

    def pose_at(self, t: float) -> Pose | None:
        return self.seq.sample(t)

    # ---- edits (undoable) ----
    def _remember(self):
        self._undo.append(copy.deepcopy(self.seq))
        del self._undo[:-UNDO_DEPTH]
        self._redo.clear()
        self.dirty = True

    def undo(self):
        if self._undo:
            self._redo.append(copy.deepcopy(self.seq))
            self.seq = self._undo.pop()
            self._clamp()
            return True
        return False

    def redo(self):
        if self._redo:
            self._undo.append(copy.deepcopy(self.seq))
            self.seq = self._redo.pop()
            self._clamp()
            return True
        return False

    def _clamp(self):
        self.playhead = max(0.0, min(self.duration, self.playhead))
        if self.selected:
            si, ki = self.selected
            if si >= len(self.seq.shots) or ki >= len(self.seq.shots[si].keys):
                self.selected = None
        self.dirty = True

    def load(self, seq: Sequence):
        self.stop()
        self.seq = seq
        self.selected = None
        self._undo.clear()
        self._redo.clear()
        self.dirty = False

    def shot_at(self, t: float) -> int | None:
        got = self.seq.locate(t)
        return None if got is None else got[0]

    def space_for_key(self, default: str = "world") -> str:
        """The space a key pressed now goes into: the shot under the playhead's
        (past the end, the last shot's), else `default` for the first shot."""
        if not self.seq.shots:
            return default if default in SPACES else "world"
        idx = self.shot_at(min(self.playhead, max(0.0, self.seq.duration - 1e-6)))
        return self.seq.shots[idx].space

    def add_key(self, pos, quat, fov: float, space: str = "world") -> tuple[int, int]:
        """A key at the playhead from the camera on screen, already in
        `space_for_key()`'s space (`space` is used for a first shot). A key
        past the end extends the last shot. The playhead then moves on by
        `step` so the next press lands later."""
        self._remember()
        seq = self.seq
        if not seq.shots:
            seq.shots.append(Shot(name="Shot 1", space=space if space in SPACES else "world"))
            idx, local = 0, 0.0
        else:
            idx = self.shot_at(min(self.playhead, max(0.0, seq.duration - 1e-6)))
            local = max(0.0, self.playhead - seq.shot_start(idx))
        shot = seq.shots[idx]
        # a key on top of another replaces it
        shot.keys = [k for k in shot.keys if abs(k.t - local) > 0.02]
        key = Key(t=local, pos=tuple(pos), quat=geom.q_norm(tuple(quat)),
                  fov=max(FOV_LIMITS[0], min(FOV_LIMITS[1], fov)))
        if shot.keys and local > shot.last:
            shot.tail = 0.0                  # a key past the end: the shot now ends on it
        shot.keys.append(key)
        shot.fit()
        ki = shot.keys.index(key)
        self.selected = (idx, ki)
        # the next press lands `step` later (past the end, it extends this shot)
        self.playhead = seq.shot_start(idx) + key.t + self.step
        self.preview = False
        return idx, ki

    def _insert_shot(self, at: int, space: str) -> int:
        n = len(self.seq.shots) + 1
        self.seq.shots.insert(at, Shot(name=f"Shot {n}", space=space))
        return at

    def add_shot(self, space: str = "world") -> int:
        """An empty shot after the one under the playhead; the playhead goes to
        its start, so the next Key lands in it."""
        self._remember()
        idx = self.shot_at(min(self.playhead, max(0.0, self.seq.duration - 1e-6)))
        at = len(self.seq.shots) if idx is None else idx + 1
        self._insert_shot(at, space if space in SPACES else "world")
        self.playhead = self.seq.shot_start(at)
        self.selected = None
        self.preview = False
        return at

    def delete_selected(self) -> bool:
        """The selected key, or (with none) the shot under the playhead."""
        if self.selected:
            si, ki = self.selected
            self._remember()
            del self.seq.shots[si].keys[ki]
            self.selected = None
            self._clamp()
            return True
        idx = self.shot_at(self.playhead)
        if idx is None:
            return False
        self._remember()
        del self.seq.shots[idx]
        self._clamp()
        return True

    def move_key(self, si: int, ki: int, t_local: float, record: bool = True):
        """Retimes a key (dragging it along the timeline). The shot grows to fit."""
        if record:
            self._remember()
        shot = self.seq.shots[si]
        key = shot.keys[ki]
        key.t = max(0.0, min(3600.0, t_local))
        shot.fit()
        self.selected = (si, shot.keys.index(key))
        return self.selected

    def set_length(self, si: int, length: float, record: bool = True):
        """Drags a shot's end: never shorter than its last key."""
        if record:
            self._remember()
        self.seq.shots[si].set_length(length)
        self._clamp()

    def update_key(self, si: int, ki: int, **fields):
        """Edits a key's fields (t, pos, quat, fov, ease, or yaw/pitch/roll in degrees)."""
        self._remember()
        shot = self.seq.shots[si]
        key = shot.keys[ki]
        if "pos" in fields:
            key.pos = tuple(float(v) for v in fields["pos"])
        if "quat" in fields:
            key.quat = geom.q_norm(tuple(fields["quat"]))
        if {"yaw", "pitch", "roll"} & fields.keys():
            y, p, r = key.angles_deg()
            key.set_angles_deg(fields.get("yaw", y), fields.get("pitch", p), fields.get("roll", r))
        if "fov" in fields:
            key.fov = max(FOV_LIMITS[0], min(FOV_LIMITS[1], float(fields["fov"])))
        if fields.get("ease") in EASES:
            key.ease = fields["ease"]
        if "t" in fields:
            key.t = max(0.0, float(fields["t"]))
        shot.fit()
        self.selected = (si, shot.keys.index(key))

    def edit_shot(self, si: int, **fields):
        self._remember()
        shot = self.seq.shots[si]
        if fields.get("space") in SPACES:
            shot.space = fields["space"]
        for name in ("ease_in", "ease_out"):
            if name in fields:
                setattr(shot, name, bool(fields[name]))
        if "name" in fields:
            shot.name = str(fields["name"])[:60] or shot.name

    def set_loop(self, on: bool):
        self.seq.loop = bool(on)
        self.dirty = True

    def begin_drag(self):
        """One undo step for a whole drag: call before it, then edit with record=False."""
        self._remember()
