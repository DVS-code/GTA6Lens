# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""Takes: a recording of the scene around the player that plays back.

A take holds, from the moment Record is pressed to the moment it is pressed
again:

  * the game clock (time of day);
  * the camera on screen (ours or the game's), 30 times a second;
  * ten times a second, every actor around the player within the capture
    radius: the player, their vehicle, other vehicles (with their driver's
    model) and people on foot: model, position, rotation, velocity, how they
    move (still / walk / run / sprint / seated), whether they're dead, and
    which vehicle the player sits in.

Playback first puts the world back to the take's first frame (Reset): the
clock, the player, and a stand-in of the same model for every other actor,
with the game's own traffic and passers-by cleared away. Play then drives
everything along the recording (camera mod, mod/src/scene.rs). It is not a
replay of the game's simulation: see docs/TAKES.md for what comes back
exactly, what only approximately, and what not at all.

The file format (`<name>.g6take`, gzip-compressed JSON) is documented in
docs/TAKES.md; `Take.to_dict` / `Take.from_dict` are its reference.
"""
from __future__ import annotations

import datetime
import gzip
import json
import math
import os
from dataclasses import dataclass, field
from pathlib import Path

from . import config, geom
from .synth import safe_name

FORMAT = "gta6lens-take"
VERSION = 1
RATE = 10.0                  # actor frames a second (the mod captures every 100 ms)
CAMERA_RATE = 30.0           # camera samples a second
RADIUS = 90.0                # metres around the player
SUFFIX = ".g6take"
MAX_SECONDS = 30 * 60

KINDS = {1: "player", 2: "ped", 3: "vehicle"}
KIND_IDS = {v: k for k, v in KINDS.items()}
MOTIONS = ("still", "walk", "run", "sprint", "seated")
F_PLAYER_CAR, F_DEAD = 1, 2


@dataclass
class Actor:
    id: int
    kind: str                         # player / ped / vehicle
    model: int
    driver: int = 0                   # vehicles: the driver's model (0: none or the player)
    player_car: bool = False
    start: int = 0                    # the frame it first appears in
    # one row per frame from `start` (None: not seen that frame):
    # (pos, rot, vel, motion, flags, ride) ride: the actor id of the vehicle the player sits in, or -1
    rows: list = field(default_factory=list)

    def row(self, frame: int):
        i = frame - self.start
        if 0 <= i < len(self.rows):
            return self.rows[i]
        return None

    @property
    def key(self) -> int:
        """The key the mod knows this actor's stand-in by during playback."""
        return (self.id | 1 << 31) if self.kind == "vehicle" else self.id + 1


@dataclass
class Take:
    name: str = "Take"
    created: str = ""
    times: list = field(default_factory=list)            # frame times, seconds from the first
    clock: list = field(default_factory=list)            # seconds into the day, per frame
    actors: list = field(default_factory=list)
    cam_t: list = field(default_factory=list)            # camera sample times (s)
    cam: list = field(default_factory=list)              # (pos, quat, fov) in GTA VI's world
    radius: float = RADIUS

    @property
    def duration(self) -> float:
        ends = [self.times[-1] if self.times else 0.0, self.cam_t[-1] if self.cam_t else 0.0]
        return max(ends)

    @property
    def frames(self) -> int:
        return len(self.times)

    def counts(self) -> dict:
        out = {"player": 0, "ped": 0, "vehicle": 0}
        for a in self.actors:
            out[a.kind] = out.get(a.kind, 0) + 1
        return out

    # ---- sampling ----
    def frame_at(self, t: float) -> tuple[int, float]:
        """(frame index i, fraction 0..1 toward frame i + 1) at time t."""
        ts = self.times
        if not ts or t <= ts[0]:
            return 0, 0.0
        if t >= ts[-1]:
            return len(ts) - 1, 0.0
        lo, hi = 0, len(ts) - 1
        while hi - lo > 1:
            mid = (lo + hi) // 2
            if ts[mid] <= t:
                lo = mid
            else:
                hi = mid
        span = ts[hi] - ts[lo]
        return lo, 0.0 if span <= 1e-6 else (t - ts[lo]) / span

    def clock_at(self, t: float) -> int | None:
        if not self.clock:
            return None
        i, _ = self.frame_at(t)
        return int(self.clock[min(i, len(self.clock) - 1)])

    def targets_at(self, t: float) -> list[dict]:
        """Every actor present at t, as the mod's entity records (camlink.ent_from)
        with position and velocity on a Hermite curve between the frames
        around t, angles blended the short way round."""
        if not self.times:
            return []
        i, k = self.frame_at(t)
        span = (self.times[i + 1] - self.times[i]) if i + 1 < len(self.times) else 0.0
        by_id = {a.id: a for a in self.actors}
        out = []
        for a in self.actors:
            r0 = a.row(i)
            if r0 is None:
                continue
            r1 = a.row(i + 1) if k > 0 and span > 0 else None
            pos, rot, vel, motion, flags, ride = r0
            if r1 is not None:
                p1, rot1, v1, _, _, _ = r1
                pos = geom.hermite(pos, p1, vel, v1, k, span)
                # velocity: the curve's own slope, so the puppet's speed matches its path
                s, s2 = k, k * k
                d00, d10, d01, d11 = 6 * s2 - 6 * s, 3 * s2 - 4 * s + 1, -6 * s2 + 6 * s, 3 * s2 - 2 * s
                vel = tuple((d00 * x0 + d01 * x1) / span + d10 * m0 + d11 * m1
                            for x0, x1, m0, m1 in zip(r0[0], p1, r0[2], v1))
                rot = tuple(r + geom.wrap(q - r) * k for r, q in zip(rot, rot1))
            ride_key = 0
            if ride >= 0 and ride in by_id:
                ride_key = by_id[ride].key
            out.append({"key": a.key, "kind": KIND_IDS[a.kind], "motion": motion,
                        "flags": flags | (F_PLAYER_CAR if a.player_car else 0),
                        "model": a.model, "driver": a.driver, "ride": ride_key,
                        "pos": tuple(pos), "rot": tuple(rot), "vel": tuple(vel)})
        return out

    def camera_at(self, t: float):
        """(pos, quat, fov) of the recorded camera at t, or None."""
        ts = self.cam_t
        if not ts:
            return None
        if t <= ts[0]:
            return self.cam[0]
        if t >= ts[-1]:
            return self.cam[-1]
        lo, hi = 0, len(ts) - 1
        while hi - lo > 1:
            mid = (lo + hi) // 2
            if ts[mid] <= t:
                lo = mid
            else:
                hi = mid
        span = ts[hi] - ts[lo]
        k = 0.0 if span <= 1e-6 else (t - ts[lo]) / span
        (p0, q0, f0), (p1, q1, f1) = self.cam[lo], self.cam[hi]
        return (tuple(a + (b - a) * k for a, b in zip(p0, p1)), geom.q_slerp(q0, q1, k), f0 + (f1 - f0) * k)

    # ---- file ----
    def to_dict(self) -> dict:
        def r3(v, n):
            return [round(float(x), n) for x in v]
        actors = []
        for a in self.actors:
            rows = []
            for row in a.rows:
                if row is None:
                    rows.append(None)
                    continue
                pos, rot, vel, motion, flags, ride = row
                rows.append(r3(pos, 3) + r3(rot, 4) + r3(vel, 2) + [motion, flags, ride])
            actors.append({"id": a.id, "kind": a.kind, "model": f"{a.model:#x}",
                           "driver": f"{a.driver:#x}" if a.driver else None,
                           "player_car": a.player_car, "start": a.start, "rows": rows})
        return {
            "format": FORMAT, "version": VERSION, "name": self.name, "created": self.created,
            "rate": RATE, "radius": self.radius, "duration": round(self.duration, 3),
            "times": [round(t, 4) for t in self.times],
            "clock": list(self.clock),
            "camera": {"rate": CAMERA_RATE, "t": [round(t, 4) for t in self.cam_t],
                       "pos": [r3(c[0], 3) for c in self.cam], "quat": [r3(c[1], 5) for c in self.cam],
                       "fov": [round(c[2], 2) for c in self.cam]},
            "actors": actors,
        }

    @classmethod
    def from_dict(cls, d: dict) -> "Take":
        if not isinstance(d, dict) or d.get("format") != FORMAT:
            raise ValueError("not a GTA6Lens take")
        if int(d.get("version", 0)) > VERSION:
            raise ValueError("this take was made by a newer GTA6Lens")
        times = [float(t) for t in d.get("times") or []]
        n = len(times)
        actors = []
        for ad in d.get("actors") or []:
            kind = ad.get("kind")
            if kind not in KIND_IDS:
                continue
            rows = []
            for row in ad.get("rows") or []:
                if row is None:
                    rows.append(None)
                    continue
                if len(row) != 12:
                    raise ValueError("an actor's frame needs 12 numbers")
                v = [float(x) for x in row[:9]]
                if not all(math.isfinite(x) for x in v):
                    raise ValueError("an actor's frame isn't finite")
                rows.append((tuple(v[0:3]), tuple(v[3:6]), tuple(v[6:9]),
                             int(row[9]), int(row[10]), int(row[11])))
            start = int(ad.get("start", 0))
            if start < 0 or start + len(rows) > n:
                raise ValueError("an actor runs past the take's frames")
            actors.append(Actor(id=int(ad["id"]), kind=kind, model=int(str(ad["model"]), 0),
                                driver=int(str(ad["driver"]), 0) if ad.get("driver") else 0,
                                player_car=bool(ad.get("player_car")), start=start, rows=rows))
        cam = d.get("camera") or {}
        ct = [float(t) for t in cam.get("t") or []]
        cps, cqs, cfs = cam.get("pos") or [], cam.get("quat") or [], cam.get("fov") or []
        if not (len(ct) == len(cps) == len(cqs) == len(cfs)):
            raise ValueError("the camera track's lists differ in length")
        clock = [int(c) for c in d.get("clock") or []]
        return cls(name=str(d.get("name") or "Take")[:80], created=str(d.get("created") or ""),
                   times=times, clock=clock, actors=actors, cam_t=ct,
                   cam=[(tuple(p), geom.q_norm(tuple(q)), float(f)) for p, q, f in zip(cps, cqs, cfs)],
                   radius=float(d.get("radius") or RADIUS))


# ---------------------------------------------------------------- recording
class Recorder:
    """Builds a take from what the mod captures (camlink.read_scene)."""

    def __init__(self, name: str = "Take"):
        self.take = Take(name=name, created=datetime.datetime.now().isoformat(timespec="seconds"))
        self._t0: float | None = None
        self._frame = None
        self._ids: dict[int, tuple[int, int]] = {}         # mod key -> (actor id, model)
        self._next_id = 0
        self._cam_next = 0.0

    @property
    def seconds(self) -> float:
        return self.take.duration

    def add_frame(self, scene: dict) -> bool:
        """One captured frame (a new `frame` number). False if it was seen already."""
        if scene is None or scene["frame"] == self._frame:
            return False
        self._frame = scene["frame"]
        if self._t0 is None:
            self._t0 = scene["t"]
        tk = self.take
        t = scene["t"] - self._t0
        if tk.times and t <= tk.times[-1]:
            return False
        if t > MAX_SECONDS:
            return False
        fi = len(tk.times)
        tk.times.append(t)
        tk.clock.append(int(scene["clock"]))
        actor_of: dict[int, Actor] = {}
        for e in scene["ents"]:
            kind = KINDS.get(e["kind"])
            if kind is None:
                continue
            got = self._ids.get(e["key"])
            if got is None or got[1] != e["model"] or (kind == "player") != (tk.actors[got[0]].kind == "player"):
                aid = self._next_id
                self._next_id += 1
                self._ids[e["key"]] = (aid, e["model"])
                tk.actors.append(Actor(id=aid, kind=kind, model=e["model"], driver=e["driver"],
                                       player_car=bool(e["flags"] & F_PLAYER_CAR), start=fi))
            actor_of[e["key"]] = tk.actors[self._ids[e["key"]][0]]
        for e in scene["ents"]:
            a = actor_of.get(e["key"])
            if a is None:
                continue
            ride = -1
            if e["ride"] and e["ride"] in actor_of:
                ride = actor_of[e["ride"]].id
            if e["flags"] & F_PLAYER_CAR:
                a.player_car = True
            if e["driver"] and not a.driver:
                a.driver = e["driver"]
            while a.start + len(a.rows) < fi:
                a.rows.append(None)
            a.rows.append((tuple(e["pos"]), tuple(e["rot"]), tuple(e["vel"]),
                           int(e["motion"]), int(e["flags"]) & F_DEAD, ride))
        return True

    def add_camera(self, t_abs: float, cam) -> bool:
        """The camera on screen at the mod's clock time t_abs (pos, quat, fov),
        kept at CAMERA_RATE."""
        if cam is None or self._t0 is None:
            return False
        t = t_abs - self._t0
        if t < self._cam_next or t < 0:
            return False
        self._cam_next = t + 1.0 / CAMERA_RATE * 0.9
        self.take.cam_t.append(t)
        self.take.cam.append((tuple(cam[0]), tuple(cam[1]), float(cam[2])))
        return True

    def finish(self) -> Take:
        tk = self.take
        # trailing gaps go: an actor ends on its last seen frame
        for a in tk.actors:
            while a.rows and a.rows[-1] is None:
                a.rows.pop()
        tk.actors = [a for a in tk.actors if a.rows]
        return tk


# ---------------------------------------------------------------- files
def takes_dir() -> Path:
    p = config.data_dir() / "takes"
    p.mkdir(parents=True, exist_ok=True)
    return p


def save(take: Take, folder: Path | None = None) -> Path:
    folder = folder or takes_dir()
    path = folder / (safe_name(take.name) + SUFFIX)
    tmp = path.with_suffix(".tmp")
    with gzip.open(tmp, "wt", encoding="utf-8") as f:
        json.dump(take.to_dict(), f, separators=(",", ":"))
    os.replace(tmp, path)
    return path


def load(path) -> Take:
    with gzip.open(Path(path), "rt", encoding="utf-8") as f:
        return Take.from_dict(json.load(f))


def path_of(name: str, folder: Path | None = None) -> Path:
    return (folder or takes_dir()) / (safe_name(name) + SUFFIX)


def list_saved(folder: Path | None = None) -> list[str]:
    folder = folder or takes_dir()
    return sorted((p.name[: -len(SUFFIX)] for p in folder.glob("*" + SUFFIX)), key=str.lower)


def unique_name(base: str, folder: Path | None = None) -> str:
    names = {n.lower() for n in list_saved(folder)}
    base = safe_name(base)
    if base.lower() not in names:
        return base
    n = 2
    while f"{base} {n}".lower() in names:
        n += 1
    return f"{base} {n}"
